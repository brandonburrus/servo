//! The provider Servo's sessions ask.

use std::collections::HashMap;
use std::sync::Arc;

use futures::stream::BoxStream;
use servo_agent_sdk::protocol::{ModelDelta, ModelRequest, ReasoningEffort, WireRequest};
use servo_agent_sdk::{
    CancellationToken, Error, ListedModel, ModelListFormat, Provider, ProviderEndpoint,
    ProviderFactory, Result,
};
use tokio::sync::Mutex;

use crate::API;
use crate::body::{self, ENCODER_VERSION};
use crate::live;
use crate::runtime::Runtime;

/// The one place Copilot accounts are at.
const GITHUB: &str = "https://github.com";

/// Makes the providers of every model, which share the runtimes.
#[derive(Clone, Default)]
pub(crate) struct CopilotFactory {
    runtimes: Arc<Runtimes>,
}

/// The running programs, by the token each is signed in with.
#[derive(Default)]
struct Runtimes(Mutex<HashMap<Option<String>, Arc<Runtime>>>);

impl Runtimes {
    /// The program signed in with `token`, started if there is none.
    async fn get(&self, token: Option<&str>) -> Result<Arc<Runtime>> {
        // Held while one starts, so that two first requests start one.
        let mut runtimes = self.0.lock().await;
        let token = token.map(str::to_owned);
        if let Some(runtime) = runtimes.get(&token) {
            if !runtime.connection.is_closed() {
                return Ok(Arc::clone(runtime));
            }
            runtimes.remove(&token);
        }
        let runtime = Runtime::start(token.as_deref()).await?;
        // One that is not signed in is not kept, so signing in is seen by the next try.
        runtime.check_signed_in().await?;
        runtimes.insert(token, Arc::clone(&runtime));
        Ok(runtime)
    }
}

/// The token of `endpoint`, when it has one, having refused what cannot be honored.
fn token(endpoint: &ProviderEndpoint) -> Result<Option<String>> {
    if let Some(url) = endpoint.base_url.as_deref()
        && url.trim_end_matches('/') != GITHUB
    {
        return Err(Error::Invalid(format!(
            "a GitHub Copilot provider is at {GITHUB}: remove its base_url"
        )));
    }
    if let Some(name) = endpoint.headers.keys().next() {
        return Err(Error::Invalid(format!(
            "GitHub Copilot takes no headers from Servo: remove {name} from this provider"
        )));
    }
    if let Some(name) = endpoint.extra_body.keys().next() {
        return Err(Error::Invalid(format!(
            "GitHub Copilot takes no extra_body: remove {name} from this provider"
        )));
    }
    Ok(endpoint.api_key.clone().filter(|key| !key.is_empty()))
}

#[async_trait::async_trait]
impl ProviderFactory for CopilotFactory {
    fn api(&self) -> &str {
        API
    }

    fn create(&self, endpoint: &ProviderEndpoint, model: &str) -> Result<Arc<dyn Provider>> {
        Ok(Arc::new(CopilotProvider {
            runtimes: Arc::clone(&self.runtimes),
            token: token(endpoint)?,
            model: model.to_owned(),
        }))
    }

    fn known_encoder_version(&self) -> Option<u32> {
        Some(ENCODER_VERSION)
    }

    async fn list_models(
        &self,
        endpoint: &ProviderEndpoint,
        _format: ModelListFormat,
    ) -> Result<Option<Vec<ListedModel>>> {
        let runtime = self.runtimes.get(token(endpoint)?.as_deref()).await?;
        runtime.models().await.map(Some)
    }
}

struct CopilotProvider {
    runtimes: Arc<Runtimes>,
    token: Option<String>,
    model: String,
}

#[async_trait::async_trait]
impl Provider for CopilotProvider {
    fn id(&self) -> &str {
        API
    }

    fn encode(&self, req: &ModelRequest) -> Result<WireRequest> {
        Ok(WireRequest::new(body::encode(&self.model, req)?).with_stream(true))
    }

    fn encoder_version(&self) -> u32 {
        ENCODER_VERSION
    }

    fn accepts_reasoning_effort(&self, effort: &ReasoningEffort) -> Result<()> {
        body::check_effort(&self.model, effort)
    }

    async fn prepare(&self) -> Result<()> {
        self.runtimes.get(self.token.as_deref()).await.map(drop)
    }

    async fn send(
        &self,
        wire: WireRequest,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        let body = serde_json::from_slice(&wire.body)
            .map_err(|error| Error::Invalid(format!("the request could not be read: {error}")))?;
        let runtime = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(Error::Other("request cancelled".to_owned())),
            runtime = self.runtimes.get(self.token.as_deref()) => runtime?,
        };
        live::send(runtime, body, cancel).await
    }
}

#[cfg(test)]
mod tests;
