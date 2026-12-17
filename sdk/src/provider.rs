//! What a model endpoint implements.

use crate::protocol::{ModelDelta, ModelRequest, ReasoningEffort, WireRequest};
use async_trait::async_trait;
use futures::stream::BoxStream;
use tokio_util::sync::CancellationToken;

use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use crate::Result;

/// One endpoint a provider factory is asked to serve.
///
/// The host resolves keys and config into this type so a plugin never depends on
/// the host's configuration types.
#[derive(Clone, PartialEq, Eq)]
pub struct ProviderEndpoint {
    /// The configured `api` dialect id this endpoint speaks.
    pub api: String,
    /// The base URL, without the client's trailing path.
    pub base_url: Option<String>,
    /// The resolved API key, when the endpoint requires one.
    pub api_key: Option<String>,
    /// Provider-specific knobs passed through to the wire body.
    pub extra_body: Map<String, Value>,
    /// Additional request headers.
    pub headers: BTreeMap<String, String>,
}

impl ProviderEndpoint {
    /// An endpoint speaking `api` with defaults for the rest.
    #[must_use]
    pub fn new(api: impl Into<String>) -> Self {
        Self {
            api: api.into(),
            base_url: None,
            api_key: None,
            extra_body: Map::new(),
            headers: BTreeMap::new(),
        }
    }
}

/// The key, header values, and body values can all carry credentials, so a
/// plugin that logs an endpoint shows only their names.
impl fmt::Debug for ProviderEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const REDACTED: &str = "[redacted]";
        f.debug_struct("ProviderEndpoint")
            .field("api", &self.api)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| REDACTED))
            .field(
                "extra_body",
                &self
                    .extra_body
                    .keys()
                    .map(|name| (name, REDACTED))
                    .collect::<BTreeMap<_, _>>(),
            )
            .field(
                "headers",
                &self
                    .headers
                    .keys()
                    .map(|name| (name, REDACTED))
                    .collect::<BTreeMap<_, _>>(),
            )
            .finish()
    }
}

/// A plugin-supplied encoder implementation selected by `providers.*.api`.
pub trait ProviderFactory: Send + Sync {
    /// The `api` value this factory implements.
    fn api(&self) -> &str;

    /// Build a provider serving one configured endpoint and model.
    fn create(&self, endpoint: &ProviderEndpoint, model: &str) -> Result<Arc<dyn Provider>>;
}

/// One endpoint dialect, encoding the canonical transcript for the wire.
///
/// A provider is a thin encoder plus a transport. It does not decide the
/// conversation, does not retry (the harness wraps `send` for that), and holds no
/// session state: the canonical transcript belongs to servo, and the provider
/// only ever sees the [`ModelRequest`] it is handed.
///
/// The same implementation serves many endpoints. `providers.<name>.api` in the
/// config picks the implementation, and `id` returns the `api` value, so two
/// configured endpoints sharing a dialect share an `id` but not a `base_url`.
#[async_trait]
pub trait Provider: Send + Sync {
    /// The `api` value this implementation answers to, e.g. `chat_completions`.
    fn id(&self) -> &str;

    /// Encode the canonical request into wire bytes.
    ///
    /// Deterministic: the same request and `encoder_version` must produce
    /// identical bytes, so a stored `body_sha256` can be checked by re-encoding.
    /// That rules out unordered maps and timestamps in anything this touches.
    fn encode(&self, req: &ModelRequest) -> Result<WireRequest>;

    /// Bumped whenever `encode` output changes. Bump it in the same commit as any
    /// change that would alter bytes, so stored hashes stay interpretable.
    fn encoder_version(&self) -> u32;

    /// Whether this dialect can ask for `effort` on the wire.
    ///
    /// The default accepts every level: a model's configured capabilities
    /// decide what is offered, and a dialect that has no such knob refuses
    /// before the request is built.
    fn accepts_reasoning_effort(&self, _effort: &ReasoningEffort) -> Result<()> {
        Ok(())
    }

    /// Send an encoded request and stream deltas back.
    ///
    /// The stream ends after a [`ModelDelta::Finish`]. Cancelling the token must
    /// stop the request promptly, and a stream that is simply dropped must not
    /// leave a task running. `'static` on the stream lets the caller hold it
    /// across turns without borrowing the provider.
    async fn send(
        &self,
        wire: WireRequest,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_endpoint_debugs_without_its_key_header_values_or_body_values() {
        let mut endpoint = ProviderEndpoint::new("chat_completions");
        endpoint.base_url = Some("https://api.example.test/v1".to_owned());
        endpoint.api_key = Some("sk-do-not-print".to_owned());
        endpoint
            .headers
            .insert("x-team".to_owned(), "header-do-not-print".to_owned());
        endpoint.extra_body.insert(
            "user".to_owned(),
            serde_json::json!({ "token": "body-do-not-print" }),
        );
        let printed = format!("{endpoint:?}");
        assert!(!printed.contains("do-not-print"), "{printed}");
        for shown in [
            "chat_completions",
            "https://api.example.test/v1",
            "x-team",
            "user",
            "[redacted]",
        ] {
            assert!(printed.contains(shown), "{shown}: {printed}");
        }
    }

    #[test]
    fn an_endpoint_with_nothing_secret_debugs_as_empty_rather_than_redacted() {
        let printed = format!("{:?}", ProviderEndpoint::new("chat_completions"));
        assert!(printed.contains("api_key: None"), "{printed}");
        assert!(!printed.contains("[redacted]"), "{printed}");
    }

    /// Providers are handed out behind a trait object, so both the borrowed and
    /// the owned form have to compile.
    #[test]
    fn a_provider_is_usable_as_a_trait_object() {
        fn borrowed(_: &dyn Provider) {}
        fn owned(_: Box<dyn Provider>) {}
        fn assert_send_sync<T: Send + Sync + ?Sized>() {}
        assert_send_sync::<dyn Provider>();
        let _: [fn(&dyn Provider); 1] = [borrowed];
        let _: [fn(Box<dyn Provider>); 1] = [owned];
    }
}
