//! Google's Generate Content API.
//!
//! One `POST {base_url}/models/{model}:streamGenerateContent` per request, read as
//! server-sent events. Three things set it apart from Chat Completions: the model
//! and the choice to stream are in the URL, a signature can come on any part of a
//! reply and has to go back on that part, and nothing in the stream marks its end.

use reqwest::Url;
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{Error, Result};

use crate::config::{CacheMode, GENERATE_CONTENT_API};
use crate::provider::api::{Api, any_forced_call, list_as, send_as};
use crate::provider::chat_completions::validate_knobs;
use crate::provider::list::Publisher;
use crate::provider::{FrozenEncoders, GOOGLE_BETA_URL, ThinkingRule, key_header};

pub(super) mod decode;
pub(crate) mod encoder;

pub(super) const API: Api = Api {
    name: GENERATE_CONTENT_API,
    type_name: "GenerateContent",
    default_url: GOOGLE_BETA_URL,
    url,
    auth: |_, _, key| key_header("x-goog-api-key", key),
    own_headers: (
        &["accept", "content-type", "x-goog-api-key"],
        "servo sends x-goog-api-key, content-type, and accept",
    ),
    refuse_settings: refuse_stored_or_discarded,
    refuse_forced_call: any_forced_call,
    refuse_unsendable: |_, _, req| refuse_unsendable(&req.params),
    encode: encoder::encode_body,
    encoders: FrozenEncoders {
        current: encoder::ENCODER_VERSION,
        supported: encoder::SUPPORTED_ENCODER_VERSIONS,
        encode_at: encoder::encode_body_at,
    },
    send: send_as::<decode::Decoder>,
    report: name_the_invalid_key,
    publisher: Publisher::Google,
    list: list_as::<decode::Decoder>,
    cache_mode: CacheMode::Prefix,
    takes_cache_markers: false,
    takes_cache_key: false,
    requires_output_limit: false,
    has_google_response_format: true,
    thinking: Some(ThinkingRule::Model),
    signs_text: true,
};

/// The URL of one request. A model's name can come from a gateway with a `/` in
/// it, which stays, and with characters a path cannot hold, which are escaped.
///
/// An error names it without its query, which would only be redacted.
fn url(base_url: &str, model: &str, stream: bool) -> Result<(String, String)> {
    let unusable = || {
        Error::Invalid(format!(
            "{} is not a base_url a request can be sent to",
            servo_agent_plugin_sdk::redacted_url(base_url)
        ))
    };
    // A URL parser drops tabs and newlines, which would let one hide a `..`.
    if model.contains(char::is_control) {
        return Err(Error::Invalid(
            "the model id has a control character in it".to_owned(),
        ));
    }
    let mut url = Url::parse(base_url).map_err(|_| unusable())?;
    let method = if stream {
        "streamGenerateContent"
    } else {
        "generateContent"
    };
    url.path_segments_mut()
        .map_err(|()| unusable())?
        .pop_if_empty()
        .push("models")
        .extend(format!("{model}:{method}").split('/'));
    if stream {
        url.query_pairs_mut().append_pair("alt", "sse");
    }
    let mut shown = url.clone();
    shown.set_query(None);
    Ok((url.into(), shown.into()))
}

/// Refuse the fields that depend on what Google stored, which the log could not
/// rebuild, and the one that pays for answers Servo does not read. Google takes
/// every field in snake case too.
pub(super) fn refuse_stored_or_discarded(body: &Map<String, Value>) -> Result<()> {
    let refuse = |key: &str, why: &str| {
        Err(Error::Invalid(format!(
            "{key} {why}; remove {key} from the endpoint's extra_body or the request params"
        )))
    };
    for key in [
        "cachedContent",
        "cached_content",
        "continuationToken",
        "continuation_token",
    ] {
        if body.get(key).is_some_and(|value| !value.is_null()) {
            return refuse(key, "names data google stored, which servo does not use");
        }
    }
    let asks_for_more = ["generationConfig", "generation_config"]
        .into_iter()
        .filter_map(|key| body.get(key))
        .flat_map(|config| [config.get("candidateCount"), config.get("candidate_count")])
        .flatten()
        .filter_map(Value::as_f64)
        .any(|count| count > 1.0);
    if asks_for_more {
        return refuse(
            "generationConfig.candidateCount",
            "asks for more than one answer, but servo reads one and would discard the rest",
        );
    }
    Ok(())
}

/// The refusals for a request about to be sent. The encoder does not make them, so
/// a record of what an older build sent can always be encoded again.
fn refuse_unsendable(params: &Map<String, Value>) -> Result<()> {
    refuse_stored_or_discarded(params)?;
    validate_knobs(params, &Map::new())?;
    if params.get("parallel_tool_calls") == Some(&Value::Bool(false)) {
        return Err(Error::Invalid(
            "the generate_content api cannot turn parallel tool calls off; remove \
             parallel_tool_calls from the model's request settings"
                .to_owned(),
        ));
    }
    Ok(())
}

/// Report an unknown key with the status every other endpoint has for it.
pub(super) fn name_the_invalid_key(mut error: Error) -> Error {
    if let Error::Status {
        status, api_error, ..
    } = &mut error
    {
        let code = api_error.as_ref().and_then(|error| error.code.as_deref());
        *status = decode::status_for(*status, code);
    }
    error
}

#[cfg(test)]
mod tests;
