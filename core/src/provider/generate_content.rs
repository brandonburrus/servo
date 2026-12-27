//! Google's Generate Content API.
//!
//! One `POST {base_url}/models/{model}:streamGenerateContent` per request, read as
//! server-sent events. Three things set it apart from Chat Completions: the model
//! and the choice to stream are in the URL, a signature can come on any part of a
//! reply and has to go back on that part, and nothing in the stream marks its end.

use std::fmt;

use async_trait::async_trait;
use futures::stream::BoxStream;
use reqwest::Url;
use reqwest::header::HeaderMap;
use serde_json::{Map, Value};
use servo_agent_sdk::{
    EndpointSecrets, Error, ModelDelta, ModelRequest, Provider, Result, WireRequest,
};
use tokio_util::sync::CancellationToken;

use crate::config::{Endpoint, GENERATE_CONTENT_API};
use crate::provider::chat_completions::validate_knobs;
use crate::provider::http::{self, Timeouts, build_headers};

pub(super) mod decode;
pub(crate) mod encoder;

/// The headers this provider sets on every request.
pub(super) const OWN_HEADERS: &[&str] = &["accept", "content-type", "x-goog-api-key"];
pub(super) const OWN_HEADERS_HINT: &str = "servo sends x-goog-api-key, content-type, and accept";

pub(crate) struct GenerateContent {
    base_url: String,
    model: String,
    api_key: String,
    extra_body: Map<String, Value>,
    headers: HeaderMap,
    secrets: EndpointSecrets,
    client: reqwest::Client,
}

impl fmt::Debug for GenerateContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GenerateContent")
            .field("base_url", &servo_agent_sdk::redacted_url(&self.base_url))
            .field("model", &self.model)
            // Values can be credentials, so only the names are printed.
            .field("extra_body", &self.extra_body.keys().collect::<Vec<_>>())
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl GenerateContent {
    pub(crate) fn with_key(
        endpoint: &Endpoint,
        model: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Result<Self> {
        refuse_stored_or_discarded(&endpoint.extra_body)?;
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

    /// The URL of one request. A model's name can come from a gateway with a `/` in
    /// it, which stays, and with characters a path cannot hold, which are escaped.
    fn url(&self, stream: bool) -> Result<Url> {
        let unusable = || {
            Error::Invalid(format!(
                "{} is not a base_url a request can be sent to",
                servo_agent_sdk::redacted_url(&self.base_url)
            ))
        };
        // A URL parser drops tabs and newlines, which would let one hide a `..`.
        if self.model.contains(char::is_control) {
            return Err(Error::Invalid(
                "the model id has a control character in it".to_owned(),
            ));
        }
        let mut url = Url::parse(&self.base_url).map_err(|_| unusable())?;
        let method = if stream {
            "streamGenerateContent"
        } else {
            "generateContent"
        };
        url.path_segments_mut()
            .map_err(|()| unusable())?
            .pop_if_empty()
            .push("models")
            .extend(format!("{}:{method}", self.model).split('/'));
        if stream {
            url.query_pairs_mut().append_pair("alt", "sse");
        }
        Ok(url)
    }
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

#[async_trait]
impl Provider for GenerateContent {
    fn id(&self) -> &str {
        GENERATE_CONTENT_API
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
        let url = self.url(wire.declared_stream().unwrap_or(true))?;
        // An error names the URL without its query, which would only be redacted.
        let mut shown = url.clone();
        shown.set_query(None);
        let request = self
            .client
            .post(url)
            .headers(self.headers.clone())
            .header("x-goog-api-key", &self.api_key);
        let timeouts = Timeouts::default();
        http::send::<decode::Decoder>(
            request,
            shown.as_str(),
            wire,
            cancel,
            &self.secrets,
            timeouts,
        )
        .await
        .map_err(name_the_invalid_key)
    }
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
