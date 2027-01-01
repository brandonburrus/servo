//! Models that a plugin answers for.

use std::fmt;
use std::sync::Arc;

use futures::future::BoxFuture;
use serde_json::json;

use super::session::Session;
use crate::protocol::plugins::{
    AskProvider, ConnectProvider, ListProviderModels, OfferedProvider, PROVIDER_TOLD, ProviderAt,
    ProviderModel, ProviderModels, ProviderPart, ProviderProblem, ProviderRequest, ProviderSaid,
};

type Run<Asked, T, E> = Arc<dyn Fn(Asked) -> BoxFuture<'static, Result<T, E>> + Send + Sync>;

/// A model is asked with the conversation, where the provider is, and a way to answer.
type Asked = (ProviderRequest, ProviderAt, ProviderAnswer);

/// A service with models. The providers in the config that have its `api` use it.
#[derive(Clone)]
pub struct Provider {
    pub(super) offered: OfferedProvider,
    ask: Option<Run<Asked, ProviderSaid, ProviderProblem>>,
    connect: Option<Run<ProviderAt, ProviderAt, String>>,
    models: Option<Run<ProviderAt, Vec<ProviderModel>, String>>,
}

impl fmt::Debug for Provider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut provider = f.debug_struct("Provider");
        provider
            .field("offered", &self.offered)
            .finish_non_exhaustive()
    }
}

/// The answer of a model while it is written.
#[derive(Clone, Debug)]
pub struct ProviderAnswer {
    session: Session,
    call: u64,
}

impl ProviderAnswer {
    /// Show more text.
    pub fn text(&self, text: impl Into<String>) {
        let (text, keep) = (text.into(), None);
        self.part(ProviderPart::Text { text, keep });
    }

    /// Hand over a piece of any kind. A call of a tool is one piece, with all of its arguments.
    pub fn part(&self, part: ProviderPart) {
        let told = json!({"call": self.call, "part": part});
        self.session.connection().tell(PROVIDER_TOLD, &told);
    }
}

impl Provider {
    /// One whose requests `ask` sends to the service. It hands over the answer piece by piece,
    /// and returns what is known at its end. Any error becomes a problem that Servo tries again
    /// after, as with a broken connection.
    #[must_use]
    pub fn new<Fut>(
        api: impl Into<String>,
        ask: impl Fn(ProviderRequest, ProviderAt, ProviderAnswer) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = Result<ProviderSaid, ProviderProblem>> + Send + 'static,
    {
        let mut provider = Self::speaking(api, "");
        provider.offered.speaks = None;
        provider.ask = Some(Arc::new(move |(request, at, answer)| {
            Box::pin(ask(request, at, answer))
        }));
        provider
    }

    /// One that speaks `format`, such as `chat_completions`, so that Servo sends the requests.
    #[must_use]
    pub fn speaking(api: impl Into<String>, format: impl Into<String>) -> Self {
        Self {
            offered: filled!(OfferedProvider {
                api: api.into(),
                speaks: Some(format.into()),
            }),
            ask: None,
            connect: None,
            models: None,
        }
    }

    /// Say where each request of a provider made with [`speaking`](Self::speaking) goes, and
    /// with which headers. What the answer leaves out stays as the config has it. This runs
    /// before each request, so keep a token for as long as it is good.
    #[must_use]
    pub fn connect<Fut, E>(
        mut self,
        connect: impl Fn(ProviderAt) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = Result<ProviderAt, E>> + Send + 'static,
        E: fmt::Display,
    {
        self.connect = Some(shown(connect));
        self
    }

    /// Say which models there are.
    #[must_use]
    pub fn models<Fut, E>(
        mut self,
        models: impl Fn(ProviderAt) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = Result<Vec<ProviderModel>, E>> + Send + 'static,
        E: fmt::Display,
    {
        self.offered.lists = true;
        self.models = Some(shown(models));
        self
    }

    pub(super) async fn run_ask(
        &self,
        asked: AskProvider,
        session: Session,
    ) -> Result<ProviderSaid, String> {
        let ask = self.ask.as_deref().ok_or("the provider answers nothing")?;
        let call = asked.call;
        let answer = ProviderAnswer { session, call };
        let said = ask((asked.request, asked.at, answer)).await;
        Ok(said.unwrap_or_else(|problem| {
            let problem = Some(problem);
            filled!(ProviderSaid { problem })
        }))
    }

    pub(super) async fn run_connect(&self, asked: ConnectProvider) -> Result<ProviderAt, String> {
        match &self.connect {
            Some(connect) => connect(asked.at).await,
            None => Ok(ProviderAt::default()),
        }
    }

    pub(super) async fn run_models(
        &self,
        asked: ListProviderModels,
    ) -> Result<ProviderModels, String> {
        let models = match &self.models {
            Some(models) => models(asked.at).await?,
            None => Vec::new(),
        };
        Ok(filled!(ProviderModels { models }))
    }
}

fn shown<T, Fut, E>(
    run: impl Fn(ProviderAt) -> Fut + Send + Sync + 'static,
) -> Run<ProviderAt, T, String>
where
    Fut: Future<Output = Result<T, E>> + Send + 'static,
    E: fmt::Display,
{
    Arc::new(move |at| {
        let running = run(at);
        Box::pin(async move { running.await.map_err(|error| error.to_string()) })
    })
}
