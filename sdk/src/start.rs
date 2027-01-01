//! What is about to begin.

use std::any::Any;
use std::fmt;
use std::sync::Arc;

use futures::future::BoxFuture;

use super::Parts;
use super::error::Result;
use super::session::Session;
use super::tool::Context;
use servo_agent_protocol::SessionId;

type Then<T> = Box<dyn FnOnce(Session) -> BoxFuture<'static, Result<T>> + Send>;

/// Something that an agent does once this is awaited: a run, or the opening of a session.
#[must_use = "nothing begins until this is awaited"]
pub struct Start<T> {
    agent: Parts,
    id: Option<SessionId>,
    context: Option<Context>,
    then: Then<T>,
}

impl<T> fmt::Debug for Start<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Start")
            .field("agent", &self.agent)
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl<T> Start<T> {
    pub(super) fn new<Fut>(
        agent: &Parts,
        then: impl FnOnce(Session) -> Fut + Send + 'static,
    ) -> Self
    where
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        Self {
            agent: agent.clone(),
            id: None,
            context: None,
            then: Box::new(move |session| Box::pin(then(session))),
        }
    }

    /// Go on with the session `id`, and begin no other.
    pub(super) fn with_id(mut self, id: &SessionId) -> Self {
        self.id = Some(id.clone());
        self
    }

    /// Give `context` to the session, such as who the user is. The tools, hooks, and handlers
    /// get it with each call, and the model does not see it.
    pub fn context<C: Any + Send + Sync>(mut self, context: C) -> Self {
        self.context = Some(Arc::new(context));
        self
    }
}

impl<T: 'static> IntoFuture for Start<T> {
    type Output = Result<T>;
    type IntoFuture = BoxFuture<'static, Result<T>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let session = self.agent.open(self.id.as_ref(), self.context).await?;
            (self.then)(session).await
        })
    }
}
