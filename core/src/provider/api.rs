//! What sets the built-in APIs apart, one [`Api`] each, and the one provider over them.
//!
//! Every field has to be stated, so a new API answers each question about itself. A plugin's
//! API has no description here, and each reader says what it takes such an API to be.

use std::fmt;

use async_trait::async_trait;
use futures::future::BoxFuture;
use futures::stream::BoxStream;
use reqwest::header::HeaderMap;
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{
    EndpointSecrets, Error, ListedModel, ModelDelta, ModelListFormat, ModelRequest, Provider,
    ProviderEndpoint, Result, WireRequest,
};
use tokio_util::sync::CancellationToken;

use super::http::{self, Timeouts, build_headers};
use super::list::{self, Publisher};
use super::{
    FrozenEncoders, ThinkingRule, chat_completions, generate_content, interactions, messages,
    responses,
};
use crate::config::CacheMode;

/// [`Api::refuse_forced_call`].
pub(super) type ForcedCall =
    fn(model: &str, params: &Map<String, Value>, extra_body: &Map<String, Value>) -> Result<()>;

/// One built-in API.
pub(super) struct Api {
    /// What `providers.<name>.api` says.
    pub(super) name: &'static str,
    /// What the provider's `Debug` calls it.
    pub(super) type_name: &'static str,
    /// Where its own provider serves it, for an endpoint with no URL.
    pub(super) default_url: &'static str,
    /// The URL one request is posted to, and that URL as an error may name it.
    pub(super) url: fn(base_url: &str, model: &str, stream: bool) -> Result<(String, String)>,
    /// The headers that carry the key and that every request of the API has. `configured`
    /// are the ones the endpoint adds, for an API that lets one of them stand.
    pub(super) auth: fn(base_url: &str, configured: &HeaderMap, key: &str) -> Result<HeaderMap>,
    /// The headers config may not set, and what to say when it tries.
    pub(super) own_headers: (&'static [&'static str], &'static str),
    /// Refuse what the API does not take of an endpoint's `extra_body` or a model's request
    /// settings, which it would answer with an error on every request.
    pub(super) refuse_settings: fn(&Map<String, Value>) -> Result<()>,
    /// Refuse a forced tool call that `model` rejects.
    pub(super) refuse_forced_call: ForcedCall,
    /// The refusals for a request about to be sent. The encoder does not make them, so a
    /// record of what an older build sent can always be encoded again.
    pub(super) refuse_unsendable:
        fn(model: &str, extra_body: &Map<String, Value>, req: &ModelRequest) -> Result<()>,
    /// Encode a request with the current version.
    pub(super) encode: fn(&str, &Map<String, Value>, &ModelRequest) -> Result<WireRequest>,
    pub(super) encoders: FrozenEncoders,
    /// Send a request and read its reply with the API's decoder.
    pub(super) send: Send,
    /// What a failed `send` is reported as.
    pub(super) report: fn(Error) -> Error,
    /// Whose model list the API has.
    pub(super) publisher: Publisher,
    /// Read that list, with the errors of this API.
    pub(super) list: List,
    /// How the prompt cache is fed when the config does not say.
    pub(super) cache_mode: CacheMode,
    /// Whether a request can mark what the endpoint should cache.
    pub(super) takes_cache_markers: bool,
    /// Whether it takes a key that names the conversation a prompt cache belongs to.
    pub(super) takes_cache_key: bool,
    /// Whether it refuses a request that states no output limit.
    pub(super) requires_output_limit: bool,
    /// Whether Google's own hosts are asked for a structured answer in the newer form.
    pub(super) has_google_response_format: bool,
    /// Which replies' thinking a request may send back, `None` where thinking is neither
    /// signed nor encrypted.
    pub(super) thinking: Option<ThinkingRule>,
    /// Whether the provider data on a reply's text vouches for its words.
    pub(super) signs_text: bool,
}

/// Every API core speaks to a model with.
pub(super) const BUILT_IN: [&Api; 5] = [
    &chat_completions::API,
    &messages::API,
    &responses::API,
    &generate_content::API,
    &interactions::API,
];

/// The description of the built-in API named `name`.
pub(super) fn built_in(name: &str) -> Option<&'static Api> {
    BUILT_IN.into_iter().find(|api| api.name == name)
}

/// For an API that lets no setting of its own force a tool call it then rejects.
pub(super) fn any_forced_call(
    _: &str,
    _: &Map<String, Value>,
    _: &Map<String, Value>,
) -> Result<()> {
    Ok(())
}

/// The URL of an API that has one path under the base URL.
pub(super) fn under(base_url: &str, path: &str) -> Result<(String, String)> {
    let url = http::endpoint_url(base_url, path);
    Ok((url.clone(), url))
}

pub(super) type Send = for<'a> fn(
    reqwest::RequestBuilder,
    &'a str,
    WireRequest,
    CancellationToken,
    &'a EndpointSecrets,
    Timeouts,
) -> BoxFuture<'a, Result<BoxStream<'static, Result<ModelDelta>>>>;

/// [`Api::send`] with the decoder `D`.
pub(super) fn send_as<'a, D: http::Decoder>(
    request: reqwest::RequestBuilder,
    url: &'a str,
    wire: WireRequest,
    cancel: CancellationToken,
    secrets: &'a EndpointSecrets,
    timeouts: Timeouts,
) -> BoxFuture<'a, Result<BoxStream<'static, Result<ModelDelta>>>> {
    Box::pin(http::send::<D>(
        request, url, wire, cancel, secrets, timeouts,
    ))
}

pub(super) type List = for<'a> fn(
    Publisher,
    &'a str,
    &'a ProviderEndpoint,
    ModelListFormat,
) -> BoxFuture<'a, Result<Option<Vec<ListedModel>>>>;

/// [`Api::list`] with the errors of the decoder `D`.
pub(super) fn list_as<'a, D: http::Decoder>(
    publisher: Publisher,
    default_url: &'a str,
    endpoint: &'a ProviderEndpoint,
    format: ModelListFormat,
) -> BoxFuture<'a, Result<Option<Vec<ListedModel>>>> {
    Box::pin(list::models::<D>(publisher, default_url, endpoint, format))
}

/// The provider of every built-in API.
///
/// The key is captured once, when the provider is built, and never printed.
pub(super) struct HttpProvider {
    pub(super) api: &'static Api,
    pub(super) base_url: String,
    pub(super) model: String,
    api_key: String,
    pub(super) extra_body: Map<String, Value>,
    headers: HeaderMap,
    secrets: EndpointSecrets,
    client: reqwest::Client,
    pub(super) timeouts: Timeouts,
}

impl HttpProvider {
    pub(super) fn new(
        api: &'static Api,
        base_url: &str,
        extra_body: &Map<String, Value>,
        headers: &std::collections::BTreeMap<String, String>,
        model: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Result<Self> {
        (api.refuse_settings)(extra_body)?;
        let api_key = api_key.into();
        Ok(Self {
            api,
            base_url: base_url.to_owned(),
            model: model.into(),
            headers: build_headers(headers)?,
            secrets: EndpointSecrets::derive(
                Some(base_url),
                Some(&api_key),
                servo_agent_plugin_sdk::secret_header_values(headers),
                extra_body,
            ),
            api_key,
            extra_body: extra_body.clone(),
            client: super::shared_http_client(base_url).map_err(|error| {
                Error::Other(format!("could not build the http client: {error}"))
            })?,
            timeouts: Timeouts::default(),
        })
    }
}

impl fmt::Debug for HttpProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct(self.api.type_name)
            .field("base_url", &servo_agent_plugin_sdk::redacted_url(&self.base_url))
            .field("model", &self.model)
            // Values can be credentials, so only the names are printed.
            .field("extra_body", &self.extra_body.keys().collect::<Vec<_>>())
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl Provider for HttpProvider {
    fn id(&self) -> &str {
        self.api.name
    }

    fn encoder_version(&self) -> u32 {
        self.api.encoders.current
    }

    fn encode(&self, req: &ModelRequest) -> Result<WireRequest> {
        (self.api.refuse_unsendable)(&self.model, &self.extra_body, req)?;
        (self.api.encode)(&self.model, &self.extra_body, req)
    }

    async fn send(
        &self,
        wire: WireRequest,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        let stream = wire.declared_stream().unwrap_or(true);
        let (url, shown) = (self.api.url)(&self.base_url, &self.model, stream)?;
        let auth = (self.api.auth)(&self.base_url, &self.headers, &self.api_key)?;
        let request = self
            .client
            .post(url)
            .headers(self.headers.clone())
            .headers(auth);
        (self.api.send)(request, &shown, wire, cancel, &self.secrets, self.timeouts)
            .await
            .map_err(self.api.report)
    }
}

/// A [`ProviderFactory`](servo_agent_plugin_sdk::ProviderFactory) over one [`Api`].
macro_rules! factory {
    ($(#[$doc:meta])* $name:ident, $api:expr) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default)]
        pub struct $name;

        #[async_trait::async_trait]
        impl servo_agent_plugin_sdk::ProviderFactory for $name {
            fn api(&self) -> &str {
                $api.name
            }

            fn create(
                &self,
                endpoint: &servo_agent_plugin_sdk::ProviderEndpoint,
                model: &str,
            ) -> servo_agent_plugin_sdk::Result<std::sync::Arc<dyn servo_agent_plugin_sdk::Provider>> {
                Ok(std::sync::Arc::new(crate::provider::api::HttpProvider::new(
                    &$api,
                    endpoint.base_url.as_deref().unwrap_or($api.default_url),
                    &endpoint.extra_body,
                    &endpoint.headers,
                    model,
                    endpoint.api_key.clone().unwrap_or_default(),
                )?))
            }

            fn known_encoder_version(&self) -> Option<u32> {
                Some($api.encoders.current)
            }

            async fn list_models(
                &self,
                endpoint: &servo_agent_plugin_sdk::ProviderEndpoint,
                format: servo_agent_plugin_sdk::ModelListFormat,
            ) -> servo_agent_plugin_sdk::Result<Option<Vec<servo_agent_plugin_sdk::ListedModel>>> {
                ($api.list)($api.publisher, $api.default_url, endpoint, format).await
            }
        }
    };
}

pub(super) use factory;

#[cfg(test)]
mod tests;
