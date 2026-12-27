//! The OpenAI Responses API.
//!
//! One `POST {base_url}/responses` per request, read as server-sent events. The
//! whole conversation goes with every request and nothing is stored, so the
//! thinking a reply came with is encrypted and has to go back as it came.

use std::fmt;

use async_trait::async_trait;
use futures::stream::BoxStream;
use reqwest::header::HeaderMap;
use serde_json::{Map, Value};
use servo_agent_sdk::{
    EndpointSecrets, Error, ModelDelta, ModelRequest, Provider, Result, WireRequest,
};
use tokio_util::sync::CancellationToken;

use crate::config::{Endpoint, RESPONSES_API};
use crate::provider::chat_completions::validate_knobs;
use crate::provider::http::{self, Timeouts, build_headers};

pub(super) mod decode;
pub(crate) mod encoder;

pub(crate) struct Responses {
    base_url: String,
    model: String,
    api_key: String,
    extra_body: Map<String, Value>,
    headers: HeaderMap,
    secrets: EndpointSecrets,
    client: reqwest::Client,
}

impl fmt::Debug for Responses {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Responses")
            .field("base_url", &servo_agent_sdk::redacted_url(&self.base_url))
            .field("model", &self.model)
            // Values can be credentials, so only the names are printed.
            .field("extra_body", &self.extra_body.keys().collect::<Vec<_>>())
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Responses {
    pub(crate) fn with_key(
        endpoint: &Endpoint,
        model: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Result<Self> {
        refuse_unsupported(&endpoint.extra_body)?;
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

#[async_trait]
impl Provider for Responses {
    fn id(&self) -> &str {
        RESPONSES_API
    }

    fn encoder_version(&self) -> u32 {
        encoder::ENCODER_VERSION
    }

    /// The refusals are made here and not in the encoder, so a record of what an
    /// older build sent can always be encoded again.
    fn encode(&self, req: &ModelRequest) -> Result<WireRequest> {
        refuse_unsupported(&req.params)?;
        validate_knobs(&req.params, &Map::new())?;
        encoder::encode_body(&self.model, &self.extra_body, req)
    }

    async fn send(
        &self,
        wire: WireRequest,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        let url = http::endpoint_url(&self.base_url, "/responses");
        let request = self
            .client
            .post(&url)
            .headers(self.headers.clone())
            .headers(super::bearer(&self.api_key)?);
        let timeouts = Timeouts::default();
        http::send::<decode::Decoder>(request, &url, wire, cancel, &self.secrets, timeouts).await
    }
}

#[cfg(test)]
mod tests;
