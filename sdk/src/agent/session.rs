//! One conversation with an agent.

use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex, PoisonError};

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use tokio::sync::{OwnedMutexGuard, mpsc};
use tokio_util::sync::CancellationToken;

use super::error::{Error, Result};
use super::options::{Decision, Handlers, Limits, Permission, Question, Reply};
use super::program::Program;
use super::tool::{self, Context, Tool};
use crate::protocol::connection::{
    Answer as Answered, Call as Calls, CancelCommand, Interrupt, MessageBody, OfferCommands, Open,
    RunCommand, SendInput, Tell as _,
};
use crate::protocol::rpc::{CloseSession, IN_SESSION};
use crate::protocol::{
    AnswerResult, AssistantBlock, EventPayload, PermissionCause, QuestionReply, SessionId,
    StopKind, StoppedBy, TransientPayload, TurnReason,
};
use crate::{PermissionAnswer, StreamItem, Warning};

/// What a session said that somebody here does something about.
#[derive(Debug)]
pub(super) enum Heard {
    Event(Box<EventPayload>),
    /// Run a tool, and answer the call with this number.
    Run(Value, RunCommand),
    Cancel(u64),
    /// It is over.
    Ended(Option<Warning>),
}

impl Heard {
    /// What `method` with `params` says, or nothing when nobody here cares. `id` is the number
    /// of a call.
    pub(super) fn of(method: &str, id: Option<&Value>, params: &str) -> Option<Self> {
        if method == StreamItem::METHOD {
            return match serde_json::from_str(params).ok()? {
                StreamItem::Event { event, .. } => Some(Self::Event(Box::new(event.payload))),
                StreamItem::Lagged { .. } => None,
            };
        }
        if method == RunCommand::METHOD {
            return Some(Self::Run(id?.clone(), serde_json::from_str(params).ok()?));
        }
        if method == CancelCommand::METHOD {
            let cancel: CancelCommand = serde_json::from_str(params).ok()?;
            return Some(Self::Cancel(cancel.call));
        }
        None
    }
}

/// One conversation with an [`Agent`](super::Agent). It ends when this is dropped, and with the
/// program.
#[derive(Debug)]
pub struct Session {
    at: Arc<At>,
    id: SessionId,
    limits: Limits,
    asks: bool,
    /// What the run that goes on says. One run at a time has it.
    turns: Arc<tokio::sync::Mutex<Turns>>,
}

/// Where a session is open.
#[derive(Debug)]
struct At {
    program: Arc<Program>,
    handle: String,
}

impl Drop for At {
    fn drop(&mut self) {
        self.program.forget(&self.handle);
        let close = CloseSession::new(&self.handle).with_end(true);
        let _ = self.program.send(CloseSession::METHOD, json!(close));
    }
}

#[derive(Debug)]
struct Turns {
    said: mpsc::UnboundedReceiver<Said>,
    /// Whether a run began and has not been heard to end.
    at_work: bool,
}

/// What a session says of its run.
#[derive(Debug)]
enum Said {
    Event(Event),
    /// The text of a whole reply. The last one is the answer.
    Reply(String),
    /// Why a request failed.
    Problem(String),
    Over(std::result::Result<Option<AnswerResult>, Stopped>),
}

/// How a run ended that did not get to its end.
#[derive(Debug)]
struct Stopped {
    reason: TurnReason,
    by: Option<StoppedBy>,
}

/// Something that happens during a [`Run`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    /// More of what the model writes.
    Text(String),
    /// More of what the model thinks, for one that says.
    Thinking(String),
    /// The model runs a command.
    Command {
        /// The line.
        line: String,
        /// What it does, in the model's words.
        about: String,
    },
    /// The command is done.
    Output {
        /// What it printed, as the model reads it.
        text: String,
        /// How it exited. None for one that was stopped.
        exit_code: Option<i32>,
    },
    /// A request failed and is sent again, so the text since the last command comes anew.
    Again,
}

/// What the model answered at the end of a run.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Answer {
    /// Its text.
    pub text: String,
}

impl fmt::Display for Answer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// What a session is opened with, beside its description.
pub(super) struct With {
    pub(super) limits: Limits,
    pub(super) tools: Arc<[Tool]>,
    pub(super) handlers: Handlers,
    pub(super) context: Option<Context>,
}

impl Session {
    /// Go on with the session that `program` has open as `handle`.
    pub(super) async fn begin(
        program: Arc<Program>,
        handle: String,
        id: SessionId,
        with: With,
    ) -> Result<Self> {
        let heard = program.listen(&handle);
        let at = Arc::new(At { program, handle });
        let (tell, said) = mpsc::unbounded_channel();
        let asks = with.handlers.permission.is_some() || with.handlers.question.is_some();
        let session = Self {
            limits: with.limits,
            asks,
            id,
            turns: Arc::new(tokio::sync::Mutex::new(Turns {
                said,
                at_work: false,
            })),
            at: Arc::clone(&at),
        };
        let serving = Serving {
            program: Arc::downgrade(&at.program),
            handle: at.handle.clone(),
            with,
            running: Arc::default(),
            tell,
        };
        tokio::spawn(serving.serve(heard));
        at.program.call_in(&at.handle, &OfferCommands {}).await?;
        // From here on its events are heard.
        at.program.call_in(&at.handle, &Open::default()).await?;
        Ok(session)
    }

    /// What names it, for [`resume`](super::Agent::resume).
    #[must_use]
    pub fn id(&self) -> &SessionId {
        &self.id
    }

    /// Say `text`, and wait for the answer. Only one message is answered at a time, so this
    /// waits for one that is being answered.
    ///
    /// Dropping this before it is done interrupts it.
    ///
    /// # Errors
    ///
    /// When there is no answer, with why.
    pub async fn ask(&self, text: impl Into<String>) -> Result<Answer> {
        self.start(text).await?.answer().await
    }

    /// Say `text`, and wait for an answer that has the shape of `T`.
    ///
    /// The model has to support structured output.
    ///
    /// # Errors
    ///
    /// When there is no answer, or it does not fit.
    pub async fn ask_for<T>(&self, text: impl Into<String>) -> Result<T>
    where
        T: DeserializeOwned + JsonSchema,
    {
        let schema = strict(tool::schema_of::<T>());
        let typed = Typed::<T>(
            self.begin_run(text.into(), Some(schema)).await?,
            PhantomData,
        );
        typed.answer().await
    }

    /// Say `text`, and hear what happens until the answer is there.
    ///
    /// # Errors
    ///
    /// When it cannot be said.
    pub async fn start(&self, text: impl Into<String>) -> Result<Run> {
        self.begin_run(text.into(), None).await
    }

    async fn begin_run(&self, text: String, schema: Option<Map<String, Value>>) -> Result<Run> {
        let mut turns = Arc::clone(&self.turns).lock_owned().await;
        // One that was dropped was interrupted, and is over in a moment.
        while turns.at_work {
            match turns.said.recv().await {
                Some(Said::Over(_)) => turns.at_work = false,
                Some(_) => {}
                None => return Err(self.at.gone()),
            }
        }
        while turns.said.try_recv().is_ok() {}
        let terms = self.limits.terms(self.asks).with_output_schema(schema);
        let mut message = MessageBody::new(text);
        message.terms = Some(terms);
        // Before it is sent: this can be dropped while the message is on its way.
        turns.at_work = true;
        let mut run = Run {
            at: Arc::clone(&self.at),
            turns,
            answer: String::new(),
            problem: None,
            ended: None,
        };
        let message = SendInput::of(message);
        let sent = self.at.program.call_in(&self.at.handle, &message);
        if let Err(error) = sent.await {
            run.turns.at_work = false;
            return Err(error);
        }
        Ok(run)
    }

    /// Stop what is being answered, and the tool that runs for it.
    ///
    /// # Errors
    ///
    /// When the session is gone.
    pub async fn interrupt(&self) -> Result<()> {
        let interrupt = Interrupt::default();
        let stopped = self.at.program.call_in(&self.at.handle, &interrupt);
        stopped.await.map(drop)
    }

    /// End it, and wait until it has. A session that is dropped ends too, a moment later.
    ///
    /// # Errors
    ///
    /// When the session is gone already.
    pub async fn close(self) -> Result<()> {
        let close = CloseSession::new(&self.at.handle).with_end(true);
        self.at.program.call(&close).await.map(drop)
    }
}

impl At {
    fn gone(&self) -> Error {
        match self.program.is_there() {
            true => Error::Gone("it has ended".to_owned()),
            false => Error::Gone(self.program.why_over()),
        }
    }

    fn interrupt(&self) {
        let method = format!("{IN_SESSION}{}", Interrupt::METHOD);
        let params = json!({"handle": self.handle, "params": Interrupt::default()});
        let _ = self.program.send(&method, params);
    }
}

/// A message that is being answered. Dropping it before its end interrupts it.
#[derive(Debug)]
pub struct Run {
    at: Arc<At>,
    turns: OwnedMutexGuard<Turns>,
    /// The text of the last whole reply.
    answer: String,
    problem: Option<String>,
    ended: Option<Result<Option<AnswerResult>>>,
}

impl Run {
    /// What happens next, or nothing once the answer is there.
    ///
    /// Dropping this before it is done loses nothing, so it can be one branch of a `select!`.
    pub async fn next(&mut self) -> Option<Event> {
        while self.ended.is_none() {
            match self.turns.said.recv().await {
                Some(Said::Event(event)) => return Some(event),
                Some(Said::Reply(text)) => self.answer = text,
                Some(Said::Problem(why)) => self.problem = Some(why),
                Some(Said::Over(how)) => {
                    self.turns.at_work = false;
                    self.ended = Some(how.map_err(|how| self.why(how)));
                }
                None => {
                    self.turns.at_work = false;
                    self.ended = Some(Err(self.at.gone()));
                }
            }
        }
        None
    }

    /// Wait for the answer.
    ///
    /// # Errors
    ///
    /// When there is none, with why.
    pub async fn answer(mut self) -> Result<Answer> {
        self.finish().await?;
        Ok(Answer {
            text: std::mem::take(&mut self.answer),
        })
    }

    /// Stop it, and the tool that runs for it. It then ends with [`Error::Interrupted`].
    pub fn interrupt(&self) {
        self.at.interrupt();
    }

    async fn finish(&mut self) -> Result<Option<AnswerResult>> {
        while self.next().await.is_some() {}
        self.ended.take().unwrap_or_else(|| Err(self.at.gone()))
    }

    fn why(&mut self, stopped: Stopped) -> Error {
        let limit = StopKind::LIMIT;
        match (stopped.reason, stopped.by) {
            (TurnReason::Interrupted, _) => Error::Interrupted,
            (_, Some(by)) if by.kind.as_ref().is_some_and(|kind| kind.as_str() == limit) => {
                Error::Limit(by.reason)
            }
            (_, Some(by)) => Error::Failed(by.reason),
            (_, None) => {
                let why = self.problem.take();
                Error::Failed(why.unwrap_or_else(|| "the model gave no answer".to_owned()))
            }
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if self.turns.at_work {
            self.at.interrupt();
        }
    }
}

/// A run whose answer is a `T`.
struct Typed<T>(Run, PhantomData<T>);

impl<T: DeserializeOwned> Typed<T> {
    async fn answer(mut self) -> Result<T> {
        let result = self.0.finish().await?;
        let answer = std::mem::take(&mut self.0.answer);
        let Some(result) = result else {
            return Err(Error::Failed("the answer was not checked".to_owned()));
        };
        let Some(value) = result.value.filter(|_| result.valid) else {
            return Err(Error::Misfit {
                answer: result.answer.unwrap_or(answer),
                errors: result.errors,
            });
        };
        serde_json::from_value(value).map_err(|error| Error::Misfit {
            answer,
            errors: vec![crate::protocol::AnswerError::new("", error.to_string())],
        })
    }
}

/// The formats of text that providers know. Servo checks the answer, whatever they leave out.
const FORMATS: [&str; 9] = [
    "date-time",
    "time",
    "date",
    "duration",
    "email",
    "hostname",
    "ipv4",
    "ipv6",
    "uuid",
];

/// `schema` as providers take it for an answer: every object names each of its properties and
/// has no others, and nothing in it is a rule that some of them refuse.
fn strict(mut schema: Map<String, Value>) -> Map<String, Value> {
    for rule in ["minimum", "maximum", "title"] {
        schema.remove(rule);
    }
    let format = schema.get("format").and_then(Value::as_str);
    if format.is_some_and(|format| !FORMATS.contains(&format)) {
        schema.remove("format");
    }
    if let Some(one_of) = schema.remove("oneOf") {
        schema.insert("anyOf".to_owned(), one_of);
    }
    if let Some(Value::Object(named)) = schema.get("properties") {
        let names = named.keys().map(|name| json!(name)).collect();
        schema.insert("required".to_owned(), Value::Array(names));
        schema.insert("additionalProperties".to_owned(), Value::Bool(false));
    }
    for (key, value) in &mut schema {
        match (key.as_str(), value) {
            ("properties" | "$defs", Value::Object(named)) => {
                named.values_mut().for_each(make_strict);
            }
            ("anyOf" | "allOf" | "prefixItems", Value::Array(items)) => {
                items.iter_mut().for_each(make_strict);
            }
            ("items" | "additionalProperties", value) => make_strict(value),
            _ => {}
        }
    }
    schema
}

fn make_strict(value: &mut Value) {
    if let Value::Object(inner) = value {
        *inner = strict(std::mem::take(inner));
    }
}

/// Does what a session asks of this program.
struct Serving {
    program: std::sync::Weak<Program>,
    handle: String,
    with: With,
    /// What stops each tool that runs, by the number of its call.
    running: Arc<Mutex<BTreeMap<u64, CancellationToken>>>,
    tell: mpsc::UnboundedSender<Said>,
}

impl Serving {
    async fn serve(self, mut heard: mpsc::UnboundedReceiver<Heard>) {
        while let Some(heard) = heard.recv().await {
            match heard {
                Heard::Event(event) => self.event(*event),
                Heard::Run(id, asked) => self.run(id, asked),
                Heard::Cancel(call) => {
                    if let Some(cancel) = self.running().get(&call) {
                        cancel.cancel();
                    }
                }
                Heard::Ended(problem) => {
                    if let Some(problem) = problem {
                        let _ = self.tell.send(Said::Problem(problem.message));
                    }
                    break;
                }
            }
        }
        // Nobody waits for what they return.
        for cancel in self.running().values() {
            cancel.cancel();
        }
    }

    fn running(&self) -> std::sync::MutexGuard<'_, BTreeMap<u64, CancellationToken>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn run(&self, id: Value, asked: RunCommand) {
        let (number, cancel) = (asked.call, CancellationToken::new());
        self.running().insert(number, cancel.clone());
        let call = tool::Call {
            context: self.with.context.clone(),
            cancel,
        };
        let (tools, running) = (Arc::clone(&self.with.tools), Arc::clone(&self.running));
        let program = self.program.clone();
        tokio::spawn(async move {
            let done = tool::run(&tools, asked, call).await;
            let mut running = running.lock().unwrap_or_else(PoisonError::into_inner);
            running.remove(&number);
            if let Some(program) = program.upgrade() {
                program.answer(&id, json!(done));
            }
        });
    }

    fn event(&self, event: EventPayload) {
        match event {
            EventPayload::Transient(TransientPayload::ModelDelta {
                text, reasoning, ..
            }) => {
                self.tells(reasoning.filter(|it| !it.is_empty()).map(Event::Thinking));
                self.tells(text.filter(|it| !it.is_empty()).map(Event::Text));
            }
            EventPayload::ModelRetry { .. } => self.tells(Some(Event::Again)),
            EventPayload::ModelError { message, .. } => {
                let _ = self.tell.send(Said::Problem(message));
            }
            EventPayload::ModelResponse { blocks, .. } => {
                let texts = blocks.into_iter().filter_map(|block| match block {
                    AssistantBlock::Text(block) => Some(block.text),
                    _ => None,
                });
                let _ = self.tell.send(Said::Reply(texts.collect()));
            }
            EventPayload::ToolStarted {
                command,
                description,
                ..
            } => self.tells(Some(Event::Command {
                line: command,
                about: description,
            })),
            EventPayload::ToolFinished { outcome, .. } => self.tells(Some(Event::Output {
                text: outcome.output_inline,
                exit_code: outcome.exit_code,
            })),
            EventPayload::RunEnded {
                reason,
                stopped_by,
                result,
                ..
            } => {
                let how = match reason {
                    TurnReason::Completed => Ok(result),
                    reason => Err(Stopped {
                        reason,
                        by: stopped_by,
                    }),
                };
                let _ = self.tell.send(Said::Over(how));
            }
            asks => self.asks(asks),
        }
    }

    fn tells(&self, event: Option<Event>) {
        if let Some(event) = event {
            let _ = self.tell.send(Said::Event(event));
        }
    }

    /// Have the program answer what the session asks, or refuse it.
    fn asks(&self, event: EventPayload) {
        match event {
            EventPayload::PermissionRequested {
                permission_id,
                line,
                items,
                ..
            } => {
                let about = items.into_iter().flat_map(|item| match item.cause {
                    PermissionCause::Start { about, .. } => about,
                    _ => Vec::new(),
                });
                let asked = Permission {
                    line,
                    about: about.collect(),
                    context: self.with.context.clone(),
                };
                let handler = self.with.handlers.permission.clone();
                self.replies(async move {
                    let decided = match handler {
                        // One that panics did not say yes.
                        Some(handler) => tokio::spawn(handler(asked))
                            .await
                            .unwrap_or(Decision::Deny(None)),
                        None => Decision::Deny(None),
                    };
                    let answer = match decided {
                        Decision::Allow => PermissionAnswer::Once,
                        Decision::Deny(reason) => PermissionAnswer::deny(reason),
                    };
                    Answered::Permission {
                        permission_id,
                        answer,
                    }
                });
            }
            EventPayload::QuestionRequested {
                question_id,
                question,
                choices,
                multiple,
                ..
            } => {
                let asked = Question {
                    text: question,
                    choices,
                    multiple,
                    context: self.with.context.clone(),
                };
                let handler = self.with.handlers.question.clone();
                self.replies(async move {
                    let reply = match handler {
                        Some(handler) => tokio::spawn(handler(asked)).await.ok(),
                        None => None,
                    };
                    let reply = reply.map_or(QuestionReply::Unavailable, Reply::wire);
                    Answered::Question { question_id, reply }
                });
            }
            EventPayload::ApprovalRequested { approval_id, .. } => {
                self.replies(async move {
                    Answered::Approval {
                        approval_id,
                        decision: crate::ApprovalDecision::Deny,
                    }
                });
            }
            EventPayload::GrantRequested { grant_id, .. } => {
                self.replies(async move {
                    Answered::Grant {
                        grant_id,
                        decision: crate::protocol::GrantDecision::Deny,
                    }
                });
            }
            _ => {}
        }
    }

    fn replies(&self, answer: impl Future<Output = Answered> + Send + 'static) {
        let (program, handle) = (self.program.clone(), self.handle.clone());
        tokio::spawn(async move {
            let answer = answer.await;
            if let Some(program) = program.upgrade() {
                // One that was answered or taken back meanwhile is refused.
                let _ = program.call_in(&handle, &answer).await;
            }
        });
    }
}

#[cfg(test)]
mod tests;
