//! The Anthropic Messages API.
//!
//! One `POST {base_url}/messages` per request, read as server-sent events. Three
//! things set it apart from Chat Completions: thinking comes signed and has to go
//! back as it came, the prompt is cached only where a request marks it, and an
//! output limit is required.

use std::fmt;

use async_trait::async_trait;
use futures::stream::BoxStream;
use reqwest::header::HeaderMap;
use serde_json::{Map, Value};
use servo_agent_sdk::{
    EndpointSecrets, Error, ModelDelta, ModelRequest, Provider, Result, WireRequest,
};
use tokio_util::sync::CancellationToken;

use crate::config::{Endpoint, MESSAGES_API};
use crate::provider::chat_completions::validate_knobs;
use crate::provider::http::{self, Timeouts, build_headers};

pub(super) mod decode;
pub(crate) mod encoder;

/// The version of the API this build was written against.
pub(super) const API_VERSION: &str = "2026-10-21";

/// The headers this provider sets on every request. `anthropic-beta` is not one of
/// them, so a config can turn a beta on.
pub(super) const OWN_HEADERS: &[&str] =
    &["accept", "anthropic-version", "content-type", "x-api-key"];
pub(super) const OWN_HEADERS_HINT: &str =
    "servo sends x-api-key, anthropic-version, content-type, and accept";

pub(crate) struct Messages {
    base_url: String,
    model: String,
    api_key: String,
    extra_body: Map<String, Value>,
    headers: HeaderMap,
    secrets: EndpointSecrets,
    client: reqwest::Client,
}

impl fmt::Debug for Messages {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Messages")
            .field("base_url", &servo_agent_sdk::redacted_url(&self.base_url))
            .field("model", &self.model)
            // Values can be credentials, so only the names are printed.
            .field("extra_body", &self.extra_body.keys().collect::<Vec<_>>())
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Messages {
    pub(crate) fn with_key(
        endpoint: &Endpoint,
        model: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Result<Self> {
        refuse_removed_params(&endpoint.extra_body)?;
        let api_key = api_key.into();
        Ok(Self {
            base_url: endpoint.base_url.clone(),
            model: model.into(),
            headers: build_headers(&endpoint.headers)?,
            secrets: EndpointSecrets::derive(
                Some(&endpoint.base_url),
                Some(&api_key),
                servo_agent_sdk::secret_header_values(&endpoint.headers),
                &endpoint.extra_body,
            ),
            api_key,
            extra_body: endpoint.extra_body.clone(),
            client: crate::provider::shared_http_client(&endpoint.base_url).map_err(|error| {
                Error::Other(format!("could not build the http client: {error}"))
            })?,
        })
    }
}

impl Messages {
    /// Whether the key also goes where every other API of the endpoint takes it.
    /// OpenRouter documents only that place, for this API too.
    fn wants_bearer(&self) -> bool {
        let openrouter = reqwest::Url::parse(&self.base_url)
            .is_ok_and(|url| url.host_str() == Some("openrouter.ai"));
        openrouter && !self.headers.contains_key("authorization")
    }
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

/// The refusals for a request about to be sent. The encoder does not make them, so
/// a record of what an older build sent can always be encoded again.
fn refuse_unsendable(params: &Map<String, Value>) -> Result<()> {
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
    Ok(())
}

#[async_trait]
impl Provider for Messages {
    fn id(&self) -> &str {
        MESSAGES_API
    }

    fn encoder_version(&self) -> u32 {
        encoder::ENCODER_VERSION
    }

    fn encode(&self, req: &ModelRequest) -> Result<WireRequest> {
        refuse_unsendable(&req.params)?;
        // The encoder sends no choice of the request's when there is no tool.
        if !req.tools.is_empty() {
            refuse_forced_call(&self.model, &req.params, &self.extra_body)?;
        }
        encoder::encode_body(&self.model, &self.extra_body, req)
    }

    async fn send(
        &self,
        wire: WireRequest,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        let url = http::endpoint_url(&self.base_url, "/messages");
        let request = self
            .client
            .post(&url)
            .headers(self.headers.clone())
            .header("anthropic-version", API_VERSION)
            .header("x-api-key", &self.api_key);
        let request = if self.wants_bearer() {
            request.headers(crate::provider::bearer(&self.api_key)?)
        } else {
            request
        };
        let timeouts = Timeouts::default();
        http::send::<decode::Decoder>(request, &url, wire, cancel, &self.secrets, timeouts).await
    }
}

#[cfg(test)]
mod tests;
