//! What a model endpoint implements.

use crate::protocol::{ModelDelta, ModelRequest, WireRequest};
use async_trait::async_trait;
use futures::stream::BoxStream;
use tokio_util::sync::CancellationToken;

use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::Result;

/// One endpoint a provider factory is asked to serve.
///
/// The host resolves keys and config into this type so a plugin never depends on
/// the host's configuration types.
#[derive(Clone, Debug, PartialEq, Eq)]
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
