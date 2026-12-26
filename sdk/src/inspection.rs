//! A session's log in the steps a person takes it apart by.
//!
//! [`SessionHandle::inspect`](crate::SessionHandle::inspect) answers with these. A step
//! keeps the events it was made of and the lines the log holds for them, so what shows a
//! step can say everything the log knows of it, a kind of record that shipped later
//! included.

use std::fmt;
use std::sync::Arc;

use serde_json::Value;

use crate::Result;
use crate::protocol::{AgentState, Event, Message, SessionId, ToolDefinition};
use crate::session::StoredRecord;

/// What a step of a session is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StepKind {
    /// The session itself. It is the first step of every log.
    Session,
    /// The system prompt from here on.
    SystemPrompt,
    /// The tools the model is offered from here on.
    Tools,
    /// A message that something said to the agent, which is what the steps after it
    /// answer to.
    Message,
    /// What the model thought.
    Thinking,
    /// What the model said.
    Reply,
    /// A command the model asked for.
    Command,
    /// A command the person ran with `!`.
    Shell,
    /// An agent this session started.
    Agent,
    /// Anything else the log holds a record of: a change of model, a warning, an edit.
    Event,
}

/// One step of a session.
///
/// Built with [`InspectedStep::new`]: the struct is `#[non_exhaustive]` so that a field
/// added later does not stop a frontend from compiling.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct InspectedStep {
    pub kind: StepKind,
    /// What was said, thought, or sent. Of a command, what the model said it does.
    pub text: String,
    /// The message this step came after, as its place among the steps.
    pub under: Option<usize>,
    /// When it began, in milliseconds since the Unix epoch.
    pub at_ms: Option<u64>,
    /// The same instant as a clock in this place shows it: `18:22:26`.
    pub clock: String,
    /// The events the step is made of, in log order. The steps of one reply share the
    /// events of the request that it answers.
    pub events: Vec<Arc<Event>>,
    /// The record of each of `events`.
    pub records: Vec<StoredRecord>,
    /// The `seq` of the request whose reply made the step, for [`SentRequests::read`].
    pub request: Option<u64>,
    /// Which of [`Inspection::agents`](crate::Inspection::agents) the step started.
    pub agent: Option<usize>,
    /// How many requests carried it, for a system prompt or a list of tools.
    pub requests: usize,
}

impl InspectedStep {
    /// A step of `kind` that says `text`, made of no event yet.
    #[must_use]
    pub fn new(kind: StepKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            under: None,
            at_ms: None,
            clock: String::new(),
            events: Vec::new(),
            records: Vec::new(),
            request: None,
            agent: None,
            requests: 0,
        }
    }
}

/// An agent of the inspected session, or an agent of one of those.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct InspectedAgent {
    /// What it was called when it was started.
    pub label: String,
    /// The session it runs in, once it has one.
    pub session: Option<SessionId>,
    /// The agent that started it, as its place in the list. `None` for one that the
    /// inspected session started.
    pub parent: Option<usize>,
    /// How it ended. `None` while it works, or when nothing says.
    pub state: Option<AgentState>,
    /// The steps of its own log.
    pub steps: Vec<InspectedStep>,
    /// What is wrong with its log, when something is.
    pub unread: Option<String>,
    /// What it sent to its model.
    pub sent: SentRequests,
}

impl InspectedAgent {
    /// The agent `label`, whose log was not read yet.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            session: None,
            parent: None,
            state: None,
            steps: Vec::new(),
            unread: None,
            sent: SentRequests::default(),
        }
    }
}

/// One request as it went to the model, rebuilt from the log.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct SentRequest {
    /// The `seq` of its `model.request`.
    pub seq: u64,
    pub provider: String,
    pub model: String,
    /// The API it was written for.
    pub api: String,
    /// Which try at the same request it was, counted from 1.
    pub attempt: u32,
    /// What else was asked for, such as the reasoning effort, by the names the log uses.
    pub settings: Vec<(String, Value)>,
    pub system_prompt: String,
    pub tools: Vec<ToolDefinition>,
    pub messages: Vec<Message>,
    /// How many of `messages`, from the first, the request before this one had too.
    pub earlier: usize,
    /// Whether a hook changed the messages before they were sent.
    pub rewritten: bool,
    /// The body, byte for byte as it was sent, when it could be encoded again and is what
    /// the log's fingerprint says it was.
    pub body: Option<String>,
    /// Why there is no body.
    pub unverified: Option<String>,
}

impl SentRequest {
    /// The request at `seq`, with nothing in it.
    #[must_use]
    pub fn new(seq: u64, provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            seq,
            provider: provider.into(),
            model: model.into(),
            api: String::new(),
            attempt: 1,
            settings: Vec::new(),
            system_prompt: String::new(),
            tools: Vec::new(),
            messages: Vec::new(),
            earlier: 0,
            rewritten: false,
            body: None,
            unverified: None,
        }
    }
}

type ReadSent = dyn Fn(u64) -> Result<SentRequest> + Send + Sync;

/// The requests of one log, each rebuilt only when it is read.
///
/// A long session sent its transcript hundreds of times, so all of them at once would be
/// many times the size of the log.
#[derive(Clone, Default)]
pub struct SentRequests {
    read: Option<Arc<ReadSent>>,
}

impl SentRequests {
    /// Requests that `read` rebuilds, given the `seq` of a `model.request`.
    #[must_use]
    pub fn new(read: impl Fn(u64) -> Result<SentRequest> + Send + Sync + 'static) -> Self {
        Self {
            read: Some(Arc::new(read)),
        }
    }

    /// Rebuild the request at `seq`. It reads files, so not on a thread that draws.
    ///
    /// # Errors
    ///
    /// When the log no longer holds what the request was built from.
    pub fn read(&self, seq: u64) -> Result<SentRequest> {
        match &self.read {
            Some(read) => read(seq),
            None => Err(crate::Error::Other(
                "what was sent is not kept for this session".to_owned(),
            )),
        }
    }
}

impl fmt::Debug for SentRequests {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.read {
            Some(_) => "SentRequests",
            None => "SentRequests(none)",
        })
    }
}

/// The same requests, and not only ones that would read the same.
impl PartialEq for SentRequests {
    fn eq(&self, other: &Self) -> bool {
        match (&self.read, &other.read) {
            (Some(left), Some(right)) => Arc::ptr_eq(left, right),
            (left, right) => left.is_none() && right.is_none(),
        }
    }
}
