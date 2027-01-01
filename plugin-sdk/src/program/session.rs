//! The session that a plugin is in.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc;

use super::connection::{Connection, locked};
use crate::protocol::plugins::{
    AgentEnded, AskModel, AskOwner, CloseCanvas, ContextRead, EditContext, Happened, Joined,
    LineRan, Log, ModelSaid, OpenCanvas, OwnerSaid, ReadContext, ReadStore, Rename, RunLine,
    SetStatus, StartAgent, StartTurn, StopAgent, StoreScope, TellAgent, TellModel, UpdateCanvas,
    WaitForAgent, WriteStore,
};
use crate::{CancellationToken, Error, Result};

/// How many events are kept for a program that has not asked for them yet.
const EARLY_MOST: usize = 64;

/// The session that the plugin is in. A clone is the same session.
#[derive(Clone, Debug)]
pub struct Session(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    connection: Arc<Connection>,
    joined: OnceLock<Joined>,
    closed: CancellationToken,
    listeners: Mutex<Listeners>,
}

#[derive(Debug, Default)]
struct Listeners {
    all: Vec<mpsc::UnboundedSender<Happened>>,
    /// What came before the first of them.
    early: VecDeque<Happened>,
    is_over: bool,
}

/// What happens in the session, in order.
#[derive(Debug)]
pub struct Events(mpsc::UnboundedReceiver<Happened>);

impl Events {
    /// The next one. `None` once the session is over.
    pub async fn next(&mut self) -> Option<Happened> {
        self.0.recv().await
    }
}

impl Session {
    pub(super) fn new(connection: Arc<Connection>) -> Self {
        Self(Arc::new(Inner {
            connection,
            joined: OnceLock::new(),
            closed: CancellationToken::new(),
            listeners: Mutex::default(),
        }))
    }

    pub(super) fn open(&self, joined: Joined) {
        let _ = self.0.joined.set(joined);
    }

    pub(super) fn connection(&self) -> &Connection {
        &self.0.connection
    }

    pub(super) fn happened(&self, happened: &Happened) {
        let mut listeners = locked(&self.0.listeners);
        listeners.all.retain(|it| it.send(happened.clone()).is_ok());
        if listeners.all.is_empty() {
            listeners.early.push_back(happened.clone());
            if listeners.early.len() > EARLY_MOST {
                listeners.early.pop_front();
            }
        }
    }

    pub(super) fn over(&self) {
        let mut listeners = locked(&self.0.listeners);
        listeners.is_over = true;
        listeners.all.clear();
        self.0.closed.cancel();
    }

    /// Wait until the session ends.
    pub async fn closed(&self) {
        self.0.closed.cancelled().await;
    }

    /// Its id, which is empty until [`join_session`](super::join_session) returned.
    #[must_use]
    pub fn id(&self) -> &str {
        self.0.joined.get().map_or("", |it| &it.session.id)
    }

    /// The folder that the session works in.
    #[must_use]
    pub fn cwd(&self) -> &str {
        self.0.joined.get().map_or("", |it| &it.session.cwd)
    }

    /// The model at the start, as `provider/model`.
    #[must_use]
    pub fn model(&self) -> Option<&str> {
        self.0.joined.get()?.session.model.as_deref()
    }

    /// The version of Servo.
    #[must_use]
    pub fn servo(&self) -> &str {
        self.0.joined.get().map_or("", |it| &it.servo)
    }

    /// Hear of what happens from now on. The first that is made also has what happened before.
    #[must_use]
    pub fn events(&self) -> Events {
        let (tell, events) = mpsc::unbounded_channel();
        let mut listeners = locked(&self.0.listeners);
        for happened in std::mem::take(&mut listeners.early) {
            let _ = tell.send(happened);
        }
        if !listeners.is_over {
            listeners.all.push(tell);
        }
        Events(events)
    }

    /// Start a turn with this message. `cause` says what it is about, for the person.
    ///
    /// # Errors
    ///
    /// As for everything here: when Servo refuses it, such as for what `servo.uses` in the
    /// `package.json` of an installed plugin does not name, and when the session is over.
    pub async fn send(&self, text: impl Into<String>, cause: impl Into<String>) -> Result<()> {
        let (text, cause) = (text.into(), cause.into());
        self.0
            .connection
            .ask(filled!(StartTurn { text, cause }))
            .await?;
        Ok(())
    }

    /// Have the model read this with the next request, without a turn of its own.
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn tell(&self, text: impl Into<String>) -> Result<()> {
        let text = text.into();
        self.0.connection.ask(filled!(TellModel { text })).await?;
        Ok(())
    }

    /// Read the conversation.
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn context(&self) -> Result<ContextRead> {
        self.0.connection.ask(ReadContext::default()).await
    }

    /// Change what the model reads of the conversation from its next request on.
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send), and for an id that no message has.
    pub async fn edit_context(&self, edit: EditContext) -> Result<()> {
        self.0.connection.ask(edit).await?;
        Ok(())
    }

    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn rename(&self, title: impl Into<String>) -> Result<()> {
        let title = title.into();
        self.0.connection.ask(filled!(Rename { title })).await?;
        Ok(())
    }

    /// Keep a line in the session for the person.
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn log(&self, message: impl Into<String>) -> Result<()> {
        let message = message.into();
        let hint = None;
        self.0
            .connection
            .ask(filled!(Log { message, hint }))
            .await?;
        Ok(())
    }

    /// Keep a warning in the session, with how to go on.
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn warn(&self, message: impl Into<String>, hint: impl Into<String>) -> Result<()> {
        let (message, hint) = (message.into(), Some(hint.into()));
        self.0
            .connection
            .ask(filled!(Log { message, hint }))
            .await?;
        Ok(())
    }

    /// Show this beside the message field, or nothing.
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn set_status(&self, text: Option<&str>) -> Result<()> {
        let text = text.map(str::to_owned);
        self.0.connection.ask(filled!(SetStatus { text })).await?;
        Ok(())
    }

    async fn ask_owner(
        &self,
        question: &str,
        choices: &[&str],
        multiple: bool,
    ) -> Result<OwnerSaid> {
        let asked = filled!(AskOwner {
            question: question.to_owned(),
            choices: choices.iter().map(|&it| it.to_owned()).collect(),
            multiple,
        });
        self.0.connection.ask(asked).await
    }

    /// Ask the person. `None` when there is no answer.
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn ask(&self, question: &str) -> Result<Option<String>> {
        Ok(self.ask_owner(question, &[], false).await?.text)
    }

    /// Whether the person says yes.
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn confirm(&self, question: &str) -> Result<bool> {
        let said = self.choose(question, &["Yes", "No"]).await?;
        Ok(said.as_deref() == Some("Yes"))
    }

    /// Have the person choose one.
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn choose(&self, question: &str, choices: &[&str]) -> Result<Option<String>> {
        let said = self.ask_owner(question, choices, false).await?;
        Ok(said.choices.into_iter().next())
    }

    /// Have the person choose any number of them.
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn choose_several(&self, question: &str, choices: &[&str]) -> Result<Vec<String>> {
        Ok(self.ask_owner(question, choices, true).await?.choices)
    }

    /// Ask a model beside the conversation.
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn ask_model(&self, asked: AskModel) -> Result<ModelSaid> {
        self.0.connection.ask(asked).await
    }

    /// Run a line of `bash` in the sandbox of the session, under its permissions.
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send). A line that fails is no error.
    pub async fn run(&self, line: RunLine) -> Result<LineRan> {
        self.0.connection.ask(line).await
    }

    /// Start an agent, and go on while it works.
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn start_agent(&self, agent: StartAgent) -> Result<Agent> {
        let id = self.0.connection.ask(agent).await?.id;
        let session = self.clone();
        Ok(Agent { session, id })
    }

    /// Open a canvas of the plugin with `input`.
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn open_canvas(&self, name: impl Into<String>, input: Value) -> Result<()> {
        let name = name.into();
        self.0
            .connection
            .ask(filled!(OpenCanvas { name, input }))
            .await?;
        Ok(())
    }

    /// Give the page of a canvas that is open other data.
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn update_canvas(&self, name: impl Into<String>, data: impl Serialize) -> Result<()> {
        let (name, data) = (name.into(), json(data)?);
        self.0
            .connection
            .ask(filled!(UpdateCanvas { name, data }))
            .await?;
        Ok(())
    }

    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn close_canvas(&self, name: impl Into<String>) -> Result<()> {
        let name = name.into();
        self.0.connection.ask(filled!(CloseCanvas { name })).await?;
        Ok(())
    }

    /// What the plugin keeps for `scope`.
    #[must_use]
    pub fn store(&self, scope: StoreScope) -> Store {
        let session = self.clone();
        Store { session, scope }
    }
}

fn json(value: impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(|error| Error::Invalid(error.to_string()))
}

/// An agent that the plugin started.
#[derive(Clone, Debug)]
pub struct Agent {
    session: Session,
    id: String,
}

impl Agent {
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Wait until it ends.
    ///
    /// # Errors
    ///
    /// As [`Session::send`].
    pub async fn wait(&self) -> Result<AgentEnded> {
        let id = self.id.clone();
        self.session
            .0
            .connection
            .ask(filled!(WaitForAgent { id }))
            .await
    }

    /// # Errors
    ///
    /// As [`Session::send`].
    pub async fn send(&self, text: impl Into<String>) -> Result<()> {
        let (id, text) = (self.id.clone(), text.into());
        self.session
            .0
            .connection
            .ask(filled!(TellAgent { id, text }))
            .await?;
        Ok(())
    }

    /// # Errors
    ///
    /// As [`Session::send`].
    pub async fn stop(&self) -> Result<()> {
        let id = self.id.clone();
        self.session
            .0
            .connection
            .ask(filled!(StopAgent { id }))
            .await?;
        Ok(())
    }
}

/// What a plugin keeps, by its keys.
#[derive(Clone, Debug)]
pub struct Store {
    session: Session,
    scope: StoreScope,
}

impl Store {
    /// # Errors
    ///
    /// As [`Session::send`], and when what is there is no `T`.
    pub async fn get<T: DeserializeOwned>(&self, key: impl Into<String>) -> Result<Option<T>> {
        let (scope, key) = (self.scope, key.into());
        let read = self
            .session
            .0
            .connection
            .ask(filled!(ReadStore { scope, key }));
        let value = read.await?.value.map(serde_json::from_value).transpose();
        value.map_err(|error| Error::Decode(error.to_string()))
    }

    /// # Errors
    ///
    /// As [`Session::send`].
    pub async fn set(&self, key: impl Into<String>, value: impl Serialize) -> Result<()> {
        self.write(key.into(), Some(json(value)?)).await
    }

    /// # Errors
    ///
    /// As [`Session::send`].
    pub async fn delete(&self, key: impl Into<String>) -> Result<()> {
        self.write(key.into(), None).await
    }

    async fn write(&self, key: String, value: Option<Value>) -> Result<()> {
        let scope = self.scope;
        let asked = filled!(WriteStore { scope, key, value });
        self.session.0.connection.ask(asked).await?;
        Ok(())
    }
}
