//! The provider Servo's sessions ask.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex as StdMutex, PoisonError, Weak};

use futures::stream::BoxStream;
use servo_agent_plugin_sdk::protocol::{ModelDelta, ModelRequest, ReasoningEffort, WireRequest};
use servo_agent_plugin_sdk::{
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

/// The programs of this process. Each session and each agent has a plugin of its own, and so
/// does one that was loaded again. They are held here only as long as one of those is there,
/// because a program takes its private folder with it when it goes.
static SHARED: LazyLock<StdMutex<Weak<Runtimes>>> = LazyLock::new(StdMutex::default);

impl CopilotFactory {
    /// One that shares its programs with every other in this process.
    pub(crate) fn shared() -> Self {
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        let runtimes = shared.upgrade().unwrap_or_default();
        *shared = Arc::downgrade(&runtimes);
        Self { runtimes }
    }

    #[cfg(test)]
    pub(crate) fn shares_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.runtimes, &other.runtimes)
    }
}

/// The running programs, by the token each is signed in with.
#[derive(Default)]
struct Runtimes(StdMutex<HashMap<Option<String>, Arc<Slot>>>);

/// The program of one token. The lock is held while one starts, so that two first requests
/// start one.
#[derive(Default)]
struct Slot(Mutex<Option<Arc<Runtime>>>);

impl Runtimes {
    fn slot(&self, token: Option<&str>) -> Arc<Slot> {
        let mut slots = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(slots.entry(token.map(str::to_owned)).or_default())
    }

    /// The program signed in with `token`, started if there is none.
    async fn get(&self, token: Option<&str>) -> Result<Arc<Runtime>> {
        let slot = self.slot(token);
        let mut running = slot.0.lock().await;
        if let Some(runtime) = usable(&mut running) {
            return Ok(runtime);
        }
        let runtime = Runtime::start(token).await?;
        // One that is not signed in is not kept, so signing in is seen by the next try.
        runtime.check_signed_in().await?;
        Ok(Arc::clone(running.insert(runtime)))
    }
}

/// The program that is running, unless it is of no use any more. It is let go of then, and
/// ends with the last reply that still reads from it.
fn usable(running: &mut Option<Arc<Runtime>>) -> Option<Arc<Runtime>> {
    if running.as_ref().is_some_and(|runtime| runtime.is_over()) {
        *running = None;
    }
    running.clone()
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
