//! The Anthropic Messages API.
//!
//! One `POST {base_url}/messages` per request, read as server-sent events. Three
//! things set it apart from Chat Completions: thinking comes signed and has to go
//! back as it came, the prompt is cached only where a request marks it, and an
//! output limit is required.

use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{Error, ModelRequest, Result};

use crate::config::{CacheMode, MESSAGES_API};
use crate::provider::api::{Api, list_as, send_as, under};
use crate::provider::chat_completions::validate_knobs;
use crate::provider::list::Publisher;
use crate::provider::{FrozenEncoders, ThinkingRule, key_header};

pub(super) mod decode;
pub(crate) mod encoder;

/// The version of the API this build was written against.
pub(super) const API_VERSION: &str = "2026-10-21";

pub(super) const API: Api = Api {
    name: MESSAGES_API,
    type_name: "Messages",
    default_url: "https://api.anthropic.com/v1",
    url: |base_url, _, _| under(base_url, "/messages"),
    auth,
    own_headers: (
        // `anthropic-beta` is not one of them, so a config can turn a beta on.
        &["accept", "anthropic-version", "content-type", "x-api-key"],
        "servo sends x-api-key, anthropic-version, content-type, and accept",
    ),
    refuse_settings: refuse_removed_params,
    refuse_forced_call,
    refuse_unsendable,
    encode: encoder::encode_body,
    encoders: FrozenEncoders {
        current: encoder::ENCODER_VERSION,
        supported: encoder::SUPPORTED_ENCODER_VERSIONS,
        encode_at: encoder::encode_body_at,
    },
    send: send_as::<decode::Decoder>,
    report: std::convert::identity,
    publisher: Publisher::Anthropic,
    list: list_as::<decode::Decoder>,
    // Anthropic caches only where a request asks it to.
    cache_mode: CacheMode::Markers,
    takes_cache_markers: true,
    takes_cache_key: false,
    requires_output_limit: true,
    has_google_response_format: false,
    thinking: Some(ThinkingRule::Conversation),
    signs_text: true,
};

/// The key, where this API reads it, and the version of the API.
fn auth(base_url: &str, configured: &HeaderMap, key: &str) -> Result<HeaderMap> {
    let mut headers = key_header("x-api-key", key)?;
    headers.insert("anthropic-version", HeaderValue::from_static(API_VERSION));
    // OpenRouter documents only the place every other API of the endpoint takes it in,
    // for this API too.
    let openrouter =
        reqwest::Url::parse(base_url).is_ok_and(|url| url.host_str() == Some("openrouter.ai"));
    if openrouter && !configured.contains_key("authorization") {
        headers.extend(crate::provider::bearer(key)?);
    }
    Ok(headers)
}

/// Refuse the parameters this API does not have, or no longer has. It answers each
/// with a 400 on every turn, and the refusal here names the setting to remove.
pub(super) fn refuse_removed_params(body: &Map<String, Value>) -> Result<()> {
    for key in ["seed", "temperature", "top_k", "top_p"] {
        if body.get(key).is_some_and(|value| !value.is_null()) {
            return Err(Error::Invalid(format!(
                "the messages api does not take {key}; remove {key} from the endpoint's \
                 extra_body or the model's request settings"
            )));
        }
    }
    Ok(())
}

/// Refuse to force a tool call on a Claude model that answers one with a 400. Of
/// the two places that can force it, `params` wins over `extra_body`, as it does in
/// the body.
pub(super) fn refuse_forced_call(
    model: &str,
    params: &Map<String, Value>,
    extra_body: &Map<String, Value>,
) -> Result<()> {
    let set = |map: &Map<String, Value>| {
        map.get("tool_choice")
            .filter(|choice| !choice.is_null())
            .cloned()
    };
    let forced = set(params)
        .or_else(|| set(extra_body))
        .is_some_and(|choice| {
            let word = choice.as_str().or_else(|| choice["type"].as_str());
            matches!(word, Some("required" | "any" | "tool" | "function"))
        });
    if forced && rejects_forced_calls(model) {
        return Err(Error::Invalid(format!(
            "{model} does not take a tool_choice that forces a tool call; set tool_choice to \
             \"auto\", or remove it, in the model's request settings or the endpoint's extra_body"
        )));
    }
    Ok(())
}

/// Whether `model` is a Claude model that rejects a forced tool call, whatever its
/// thinking setting: Opus and Sonnet from 5.5, and Fable and Mythos from 5.1.
///
/// The version is the first number after `claude`, and the one right after it
/// unless that is a release date. A name this cannot read is sent, so that a
/// model Servo does not know is refused only by its own endpoint.
fn rejects_forced_calls(model: &str) -> bool {
    let model = model.to_ascii_lowercase();
    let Some((_, name)) = model.rsplit_once("claude") else {
        return false;
    };
    let words = || name.split(|c: char| !c.is_ascii_alphanumeric());
    let Some(first) = words().find_map(|word| match word {
        "opus" | "sonnet" => Some((5, 5)),
        "fable" | "mythos" => Some((5, 1)),
        _ => None,
    }) else {
        return false;
    };
    let mut version = words()
        .skip_while(|word| word.parse::<u32>().is_err())
        .map_while(|word| word.parse::<u32>().ok().filter(|_| word.len() <= 2));
    let Some(major) = version.next() else {
        return false;
    };
    (major, version.next().unwrap_or(0)) >= first
}

fn refuse_unsendable(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<()> {
    let params = &req.params;
    refuse_removed_params(params)?;
    validate_knobs(params, &Map::new())?;
    if params
        .get("response_format")
        .and_then(|f| f["type"].as_str())
        == Some("json_object")
    {
        return Err(Error::Invalid(
            "the messages api has no json_object response_format; use json_schema with the \
             shape you want"
                .to_owned(),
        ));
    }
    // The encoder sends no choice of the request's when there is no tool.
    if !req.tools.is_empty() {
        refuse_forced_call(model, params, extra_body)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
