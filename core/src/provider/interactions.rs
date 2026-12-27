//! The Google Interactions API.
//!
//! One `POST {base_url}/interactions` per request, read as server-sent events. Two
//! things set it apart from Chat Completions: a conversation is a list of steps
//! rather than messages, and Google keeps it unless a request says not to, so
//! every request does and carries the whole conversation itself.

use std::fmt;

use async_trait::async_trait;
use futures::stream::BoxStream;
use reqwest::header::HeaderMap;
use serde_json::{Map, Value};
use servo_agent_sdk::{
    EndpointSecrets, Error, ModelDelta, ModelRequest, Provider, Result, WireRequest,
};
use tokio_util::sync::CancellationToken;

use crate::config::{Endpoint, INTERACTIONS_API};
use crate::provider::chat_completions::validate_knobs;
use crate::provider::http::{self, Timeouts, build_headers};

mod decode;
pub(crate) mod encoder;

/// The headers this provider sets on every request. `api-revision` is not one of
/// them, so a config can pin a revision.
pub(super) const OWN_HEADERS: &[&str] = &["accept", "content-type", "x-goog-api-key"];
pub(super) const OWN_HEADERS_HINT: &str = "servo sends x-goog-api-key, content-type, and accept";

pub(crate) struct Interactions {
    base_url: String,
    model: String,
    api_key: String,
    extra_body: Map<String, Value>,
    headers: HeaderMap,
    secrets: EndpointSecrets,
    client: reqwest::Client,
}

impl fmt::Debug for Interactions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Interactions")
            .field("base_url", &servo_agent_sdk::redacted_url(&self.base_url))
            .field("model", &self.model)
            // Values can be credentials, so only the names are printed.
            .field("extra_body", &self.extra_body.keys().collect::<Vec<_>>())
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Interactions {
    pub(crate) fn with_key(
        endpoint: &Endpoint,
        model: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Result<Self> {
        refuse_params(&endpoint.extra_body)?;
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

#[async_trait]
impl Provider for Interactions {
    fn id(&self) -> &str {
        INTERACTIONS_API
    }

    fn encoder_version(&self) -> u32 {
        encoder::ENCODER_VERSION
    }

    fn encode(&self, req: &ModelRequest) -> Result<WireRequest> {
        refuse_unsendable(&req.params)?;
        encoder::encode_body(&self.model, &self.extra_body, req)
    }

    async fn send(
        &self,
        wire: WireRequest,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        let url = http::endpoint_url(&self.base_url, "/interactions");
        let request = self
            .client
            .post(&url)
            .headers(self.headers.clone())
            .header("x-goog-api-key", &self.api_key);
        let timeouts = Timeouts::default();
        http::send::<decode::Decoder>(request, &url, wire, cancel, &self.secrets, timeouts).await
    }
}

#[cfg(test)]
mod tests;
