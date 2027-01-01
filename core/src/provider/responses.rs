//! The OpenAI Responses API.
//!
//! One `POST {base_url}/responses` per request, read as server-sent events. The
//! whole conversation goes with every request and nothing is stored, so the
//! thinking a reply came with is encrypted and has to go back as it came.

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{Error, Result};

use crate::config::{CacheMode, RESPONSES_API};
use crate::provider::api::{Api, any_forced_call, list_as, send_as, under};
use crate::provider::chat_completions::{self, validate_knobs};
use crate::provider::list::Publisher;
use crate::provider::{FrozenEncoders, OPENAI_URL, ThinkingRule, bearer};

pub(super) mod decode;
pub(crate) mod encoder;

pub(super) const API: Api = Api {
    name: RESPONSES_API,
    type_name: "Responses",
    default_url: OPENAI_URL,
    url: |base_url, _, _| under(base_url, "/responses"),
    auth: |_, _, key| bearer(key),
    own_headers: (
        chat_completions::OWN_HEADERS,
        chat_completions::OWN_HEADERS_HINT,
    ),
    refuse_settings: refuse_unsupported,
    refuse_forced_call: any_forced_call,
    refuse_unsendable: |_, _, req| {
        refuse_unsupported(&req.params)?;
        validate_knobs(&req.params, &Map::new())
    },
    encode: encoder::encode_body,
    encoders: FrozenEncoders {
        current: encoder::ENCODER_VERSION,
        supported: encoder::SUPPORTED_ENCODER_VERSIONS,
        encode_at: encoder::encode_body_at,
    },
    send: send_as::<decode::Decoder>,
    report: std::convert::identity,
    publisher: Publisher::OpenAi,
    list: list_as::<decode::Decoder>,
    cache_mode: CacheMode::Prefix,
    takes_cache_markers: false,
    takes_cache_key: true,
    requires_output_limit: false,
    has_google_response_format: false,
    thinking: Some(ThinkingRule::Model),
    // On this API it is the message's `phase`, a label that has to go back even when the
    // words have changed.
    signs_text: false,
};

/// Refuse what would leave the conversation on the server, what this API does not
/// have, and what Servo would pay for and discard. `null` is the setting unset, and
/// a `false` asks for nothing.
pub(super) fn refuse_unsupported(body: &Map<String, Value>) -> Result<()> {
    const STORED: &str = "keeps the conversation on the server, and servo sends all of it with \
                          every request";
    const UNKNOWN: &str = "is not a parameter of the responses api";
    const DISCARDED: &str = "adds output servo does not read, so it would discard it";
    for (key, why) in [
        ("store", STORED),
        ("previous_response_id", STORED),
        ("conversation", STORED),
        ("background", STORED),
        ("seed", UNKNOWN),
        ("n", UNKNOWN),
        ("context_management", DISCARDED),
        ("logprobs", DISCARDED),
        ("top_logprobs", DISCARDED),
    ] {
        if body
            .get(key)
            .is_some_and(|value| !matches!(value, Value::Null | Value::Bool(false)))
        {
            return Err(Error::Invalid(format!(
                "{key} {why}; remove {key} from the endpoint's extra_body or the model's request \
                 settings"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
