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
use crate::protocol::{
    AgentState, Event, EventPayload, Message, MsgId, PromptSection, ReqId, SessionId,
    ToolDefinition,
};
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
    /// A summary put in place of older messages, with what was asked for it. One that
    /// changed nothing is one too, when the log says that it was tried.
    Compaction,
    /// The end of a turn that did not come to its own end: the person interrupted it,
    /// something stopped it, or a request failed.
    End,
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
    /// The step from which on the model is no longer sent this one, as its place among the
    /// steps: a [`Compaction`](StepKind::Compaction) whose summary it gets instead, or an
    /// [`Event`](StepKind::Event) that dropped it or found that the provider refuses it.
    pub replaced_by: Option<usize>,
    /// How many bytes the messages that a compaction or a drop took out added to a request.
    pub replaced_bytes: usize,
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
            replaced_by: None,
            replaced_bytes: 0,
        }
    }

    /// The messages of the transcript that the step is of, which is what an edit of the
    /// context names. The steps of one reply are of the same message.
    pub fn messages(&self) -> impl Iterator<Item = &MsgId> {
        self.events
            .iter()
            .filter_map(|event| match (&event.payload, self.kind) {
                (
                    EventPayload::UserMessage { msg_id, .. }
                    | EventPayload::OutsideMessage { msg_id, .. }
                    | EventPayload::DeveloperMessage { msg_id, .. }
                    | EventPayload::AgentReport { msg_id, .. }
                    | EventPayload::QuestionAnswered { msg_id, .. }
                    | EventPayload::HookContext { msg_id, .. }
                    | EventPayload::AgentDirections { msg_id, .. },
                    StepKind::Message,
                )
                | (EventPayload::ShellFinished { msg_id, .. }, StepKind::Shell)
                | (
                    EventPayload::ModelResponse { msg_id, .. },
                    StepKind::Thinking | StepKind::Reply | StepKind::Command,
                ) => Some(msg_id),
                _ => None,
            })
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
    /// Where each contribution stands in `system_prompt`. Empty when the log does not say.
    pub sections: Vec<PromptSection>,
    pub tools: Vec<ToolDefinition>,
    pub messages: Vec<Message>,
    /// How many of `messages`, from the first, the request before this one had too.
    pub earlier: usize,
    /// The others of `messages` that the request before had, by their place. They follow
    /// something that changed, such as a summary, so the model reads them again.
    pub again: Vec<usize>,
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
            sections: Vec::new(),
            tools: Vec::new(),
            messages: Vec::new(),
            earlier: 0,
            again: Vec::new(),
            rewritten: false,
            body: None,
            unverified: None,
        }
    }
}

/// What a reviewer was sent about a command, as it was kept beside the log.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SentReview {
    /// How it was told to answer.
    pub instructions: String,
    /// What it was shown of the command and its surroundings.
    pub state: String,
    /// Each question it was asked, by its id.
    pub questions: Vec<(String, String)>,
    /// All of it as it is kept, which has no format of the model's API around it.
    pub kept: String,
}

impl SentReview {
    #[must_use]
    pub fn new(
        instructions: impl Into<String>,
        state: impl Into<String>,
        questions: Vec<(String, String)>,
        kept: impl Into<String>,
    ) -> Self {
        Self {
            instructions: instructions.into(),
            state: state.into(),
            questions,
            kept: kept.into(),
        }
    }
}

/// What Servo itself asked a model beside the conversation, and what came back, as it was kept
/// beside the log.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SentAside {
    /// How the model was told to answer. `None` when it was asked with the conversation up to
    /// there and its system prompt, as for `/btw`.
    pub instructions: Option<String>,
    /// What it was given to work on.
    pub input: String,
    /// What it answered. `None` when no whole answer came.
    pub answer: Option<String>,
}

impl SentAside {
    #[must_use]
    pub fn new(
        instructions: Option<String>,
        input: impl Into<String>,
        answer: Option<String>,
    ) -> Self {
        Self {
            instructions,
            input: input.into(),
            answer,
        }
    }
}

type ReadAside = dyn Fn(&ReqId) -> Result<Option<SentAside>> + Send + Sync;
type ReadReview = dyn Fn(&ReqId) -> Result<SentReview> + Send + Sync;
type ReadSent = dyn Fn(u64) -> Result<SentRequest> + Send + Sync;

/// The requests of one log, each rebuilt only when it is read.
///
/// A long session sent its transcript hundreds of times, so all of them at once would be
/// many times the size of the log.
#[derive(Clone, Default)]
pub struct SentRequests {
    read: Option<Arc<ReadSent>>,
    review: Option<Arc<ReadReview>>,
    aside: Option<Arc<ReadAside>>,
}

impl SentRequests {
    /// Requests that `read` rebuilds, given the `seq` of a `model.request`.
    #[must_use]
    pub fn new(read: impl Fn(u64) -> Result<SentRequest> + Send + Sync + 'static) -> Self {
        Self {
            read: Some(Arc::new(read)),
            review: None,
            aside: None,
        }
    }

    /// The same, where `read` finds what a reviewer was sent, given the `req_id` of its
    /// `model.side_request`.
    #[must_use]
    pub fn with_reviews(
        mut self,
        read: impl Fn(&ReqId) -> Result<SentReview> + Send + Sync + 'static,
    ) -> Self {
        self.review = Some(Arc::new(read));
        self
    }

    /// The same, where `read` finds what one of Servo's own requests said, given the `req_id`
    /// of its `model.side_request`.
    #[must_use]
    pub fn with_asides(
        mut self,
        read: impl Fn(&ReqId) -> Result<Option<SentAside>> + Send + Sync + 'static,
    ) -> Self {
        self.aside = Some(Arc::new(read));
        self
    }

    /// What Servo itself asked as `req_id`, or `None` when that was not kept. It reads files,
    /// as [`read`](Self::read) does.
    ///
    /// # Errors
    ///
    /// When it was kept and cannot be read.
    pub fn aside(&self, req_id: &ReqId) -> Result<Option<SentAside>> {
        self.aside.as_ref().map_or(Ok(None), |read| read(req_id))
    }

    /// What the reviewer was sent as `req_id`. It reads files, as [`read`](Self::read) does.
    ///
    /// # Errors
    ///
    /// When it was not kept, or cannot be read.
    pub fn review(&self, req_id: &ReqId) -> Result<SentReview> {
        match &self.review {
            Some(read) => read(req_id),
            None => Err(crate::Error::Other(
                "what the reviewer was sent is not kept for this session".to_owned(),
            )),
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
