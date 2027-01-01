//! The Google Interactions API.
//!
//! One `POST {base_url}/interactions` per request, read as server-sent events. Two
//! things set it apart from Chat Completions: a conversation is a list of steps
//! rather than messages, and Google keeps it unless a request says not to, so
//! every request does and carries the whole conversation itself.

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{Error, Result};

use crate::config::{CacheMode, INTERACTIONS_API};
use crate::provider::api::{Api, any_forced_call, list_as, send_as, under};
use crate::provider::chat_completions::validate_knobs;
use crate::provider::list::Publisher;
use crate::provider::{FrozenEncoders, GOOGLE_URL, ThinkingRule, generate_content, key_header};

mod decode;
pub(crate) mod encoder;

pub(super) const API: Api = Api {
    name: INTERACTIONS_API,
    type_name: "Interactions",
    default_url: GOOGLE_URL,
    url: |base_url, _, _| under(base_url, "/interactions"),
    auth: |_, _, key| key_header("x-goog-api-key", key),
    // `api-revision` is not one of them, so a config can pin a revision.
    own_headers: (
        &["accept", "content-type", "x-goog-api-key"],
        "servo sends x-goog-api-key, content-type, and accept",
    ),
    refuse_settings: refuse_params,
    refuse_forced_call: any_forced_call,
    refuse_unsendable: |_, _, req| refuse_unsendable(&req.params),
    encode: encoder::encode_body,
    encoders: FrozenEncoders {
        current: encoder::ENCODER_VERSION,
        supported: encoder::SUPPORTED_ENCODER_VERSIONS,
        encode_at: encoder::encode_body_at,
    },
    send: send_as::<decode::Decoder>,
    report: std::convert::identity,
    publisher: Publisher::Google,
    // The list is Google's, whose errors are shaped as `generate_content`'s are.
    list: list_as::<generate_content::decode::Decoder>,
    cache_mode: CacheMode::Prefix,
    takes_cache_markers: false,
    takes_cache_key: false,
    requires_output_limit: false,
    has_google_response_format: false,
    thinking: Some(ThinkingRule::Provider),
    signs_text: true,
};

/// Refuse the parameters that keep the conversation at Google or continue one kept
/// there, and the sampling ones, which current models ignore or answer with a 400.
pub(super) fn refuse_params(body: &Map<String, Value>) -> Result<()> {
    let set = |body: &Map<String, Value>, key: &str| {
        body.get(key)
            .is_some_and(|value| !matches!(value, Value::Null | Value::Bool(false)))
    };
    for key in [
        "background",
        "continuation_token",
        "previous_interaction_id",
        "store",
    ] {
        if set(body, key) {
            return Err(Error::Invalid(format!(
                "{key} needs the conversation stored at google, and servo sends it whole and \
                 stores nothing there; remove {key} from the endpoint's extra_body or the \
                 model's request settings"
            )));
        }
    }
    let config = body.get("generation_config").and_then(Value::as_object);
    for key in ["temperature", "top_k", "top_p"] {
        if set(body, key) || config.is_some_and(|config| set(config, key)) {
            return Err(Error::Invalid(format!(
                "the interactions api does not take {key}; remove {key} from the endpoint's \
                 extra_body or the model's request settings"
            )));
        }
    }
    Ok(())
}

/// The refusals for a request about to be sent. The encoder does not make them, so
/// a record of what an older build sent can always be encoded again.
fn refuse_unsendable(params: &Map<String, Value>) -> Result<()> {
    refuse_params(params)?;
    validate_knobs(params, &Map::new())?;
    if params.get("parallel_tool_calls") == Some(&Value::Bool(false)) {
        return Err(Error::Invalid(
            "the interactions api cannot turn parallel tool calls off; remove \
             parallel_tool_calls from the model's request settings"
                .to_owned(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
