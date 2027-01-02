//! One conversation with an agent.

use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::Poll;
use std::time::Duration;

use futures::FutureExt as _;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use tokio::sync::oneshot::error::TryRecvError;
use tokio::sync::{OwnedMutexGuard, mpsc, oneshot};
use tokio::task::{AbortHandle, JoinHandle};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::error::{Error, Result};
use super::hooks::{Hooks, RunEnd};
use super::options::{Decision, Handlers, Limits, OnQuestion, Permission, Question};
use super::program::Program;
use super::result::{RunResult, Spent, Usage};
use super::tool::{self, Context, Tool};
use servo_agent_protocol::connection::{
    Answer as Answered, Call as Calls, CancelCommand, Interrupt, MessageBody, OfferCommands, Open,
    ReadSpending, RunCommand, RunHook, SendInput, Tell as _,
};
use servo_agent_protocol::rpc::{CloseSession, IN_SESSION};
use servo_agent_protocol::{
    AnswerResult, AssistantBlock, EventPayload, PermissionCause, QuestionReply, SessionId,
    StopKind, StoppedBy, TransientPayload, TurnReason,
};
use servo_agent_protocol::{ErrorCode, PermissionAnswer, RpcError, StreamItem, Warning};

/// How long what a run started may take to stop after it, before the next can begin.
const TO_REST: Duration = Duration::from_secs(10);

/// How long until it is tried again.
const NEXT_TRY: Duration = Duration::from_millis(50);
/// How long the hook at the end of a run may take, which is as long as Servo waits for the others.
const TO_HOOK: Duration = Duration::from_secs(60);

/// What a session said that somebody here does something about.
#[derive(Debug)]
pub(super) enum Heard {
    Event(Box<EventPayload>),
    /// Run a tool, and answer the call with this number.
    Run(Value, RunCommand),
    /// Ask a hook, and answer the call with this number.
    Hook(Value, RunHook),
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
                _ => None,
            };
        }
        if method == RunCommand::METHOD {
            return Some(Self::Run(id?.clone(), serde_json::from_str(params).ok()?));
        }
        if method == RunHook::METHOD {
            return Some(Self::Hook(id?.clone(), serde_json::from_str(params).ok()?));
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
    /// Says that a message did not get there, among what the session says.
    tell: mpsc::WeakUnboundedSender<Said>,
}

/// Where a session is open.
#[derive(Debug)]
struct At {
    program: Arc<Program>,
    handle: String,
    /// The answers to the interrupts that nobody waited for.
    interrupts: Mutex<Vec<Answering>>,
}

type Answering = oneshot::Receiver<std::result::Result<Box<RawValue>, RpcError>>;

impl Drop for At {
    fn drop(&mut self) {
        self.program.forget(&self.handle);
        let _ = self
            .program
            .send(CloseSession::METHOD, json!(self.closing()));
    }
}

#[derive(Debug)]
struct Turns {
    said: mpsc::UnboundedReceiver<Said>,
    /// Whether a run began and has not been heard to end.
    at_work: bool,
    /// The last message, on its way.
    sending: Option<JoinHandle<()>>,
}

/// What a session says of its run.
#[derive(Debug)]
enum Said {
    Event(Event),
    Over(Result<Finished>),
    /// The message was refused, so no run began.
    Unsent,
}

/// A run that got to its end.
#[derive(Debug)]
struct Finished {
    /// The text of the last reply.
    text: String,
    /// What came of the shape that was asked for.
    result: Option<AnswerResult>,
    usage: Usage,
}

/// Something that happens during a run, from [`RunStream::next`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    /// More of what the model writes.
    Text(String),
    /// More of what the model thinks, for one that says.
    Thinking(String),
    /// The model runs a command.
    #[non_exhaustive]
    Command {
        /// The line.
        line: String,
        /// What it does, in the model's words.
        about: String,
    },
    /// The command is done.
    #[non_exhaustive]
    Output {
        /// What it printed, as the model reads it.
        text: String,
        /// How it exited. None for one that was stopped.
        exit_code: Option<i32>,
    },
    /// A request failed and is sent again, so the text since the last command comes anew.
    Again,
}

/// What a session is opened with, beside its description.
pub(super) struct With {
    pub(super) limits: Limits,
    pub(super) tools: Arc<[Tool]>,
    pub(super) handlers: Handlers,
    pub(super) hooks: Hooks,
    /// Whether it went on before.
    pub(super) is_resumed: bool,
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
        let at = Arc::new(At {
            program,
            handle,
            interrupts: Mutex::default(),
        });
        let (tell, said) = mpsc::unbounded_channel();
        let asks = with.handlers.permission.is_some() || with.handlers.question.is_some();
        let session = Self {
            limits: with.limits,
            asks,
            id,
            turns: Arc::new(tokio::sync::Mutex::new(Turns {
                said,
                at_work: false,
                sending: None,
            })),
            at: Arc::clone(&at),
            tell: tell.downgrade(),
        };
        let is_resumed = with.is_resumed;
        let mut serving = Serving {
            program: Arc::downgrade(&at.program),
            handle: at.handle.clone(),
            with,
            running: Arc::default(),
            asking: Mutex::default(),
            tell,
            answer: String::new(),
            problem: None,
            spent: Spent::default(),
        };
        at.program
            .call_in(&at.handle, &OfferCommands::default())
            .await?;
        // From here on its events are heard.
        at.program.call_in(&at.handle, &Open::default()).await?;
        if is_resumed {
            serving.spent = serving.spending().await.unwrap_or_default();
        }
        tokio::spawn(serving.serve(heard));
        Ok(session)
    }

    /// What names it, for [`resume`](super::Agent::resume).
    #[must_use]
    pub fn id(&self) -> &SessionId {
        &self.id
    }

    /// Say `text`, and wait for the result. Only one message is answered at a time, so this waits
    /// for one that is being answered.
    ///
    /// Dropping this before it is done interrupts it.
    ///
    /// # Errors
    ///
    /// When there is no answer, with why.
    pub async fn run(&self, text: impl Into<String>) -> Result<RunResult> {
        self.stream(text).await?.result().await
    }

    /// Say `text`, and wait for an answer that has the shape of `T`.
    ///
    /// The model has to support structured output. It is told what a number may be, where the
    /// type says that, and nothing checks it: some providers take no such rule.
    ///
    /// # Errors
    ///
    /// When there is no answer, or it does not fit.
    pub async fn run_as<T>(&self, text: impl Into<String>) -> Result<RunResult<T>>
    where
        T: DeserializeOwned + JsonSchema,
    {
        let schema = strict(plain(tool::schema_of::<T>()));
        let mut run = self.begin_run(text.into(), Some(schema)).await?;
        let finished = run.finish().await?;
        Ok(RunResult {
            output: typed(finished.text, finished.result)?,
            usage: finished.usage,
            session: self.id.clone(),
        })
    }

    /// Say `text`, and hear what happens until the result is there.
    ///
    /// # Errors
    ///
    /// When it cannot be said.
    pub async fn stream(&self, text: impl Into<String>) -> Result<RunStream> {
        self.begin_run(text.into(), None).await
    }

    async fn begin_run(
        &self,
        text: String,
        schema: Option<Map<String, Value>>,
    ) -> Result<RunStream> {
        let mut turns = Arc::clone(&self.turns).lock_owned().await;
        // One that was dropped was interrupted, and is over in a moment.
        while turns.at_work {
            match turns.said.recv().await {
                Some(Said::Over(_) | Said::Unsent) => turns.at_work = false,
                Some(_) => {}
                None => return Err(self.at.gone()),
            }
        }
        // An interrupt says not which run it is for, so one that was for the last has to be there
        // before the next begins.
        if let Some(sending) = &mut turns.sending {
            let _ = sending.await;
            turns.sending = None;
        }
        self.at.is_interrupted().await;
        while turns.said.try_recv().is_ok() {}
        let terms = self.limits.terms(self.asks).with_output_schema(schema);
        let mut message = MessageBody::new(text);
        message.terms = Some(terms);
        // Before it is sent: this can be dropped while the message is on its way.
        turns.at_work = true;
        let (answer, answered) = oneshot::channel();
        let sending = Sending {
            at: Arc::clone(&self.at),
            message: SendInput::of(message),
            tell: self.tell.clone(),
        };
        // In a task, because whoever comes next has to know whether a run began.
        turns.sending = Some(tokio::spawn(sending.send(answer)));
        let mut run = RunStream {
            at: Arc::clone(&self.at),
            id: self.id.clone(),
            turns: Some(turns),
            ended: None,
        };
        if let Err(error) = answered.await.unwrap_or_else(|_| Err(self.at.gone())) {
            run.is_over();
            return Err(error);
        }
        Ok(run)
    }

    /// Stop what is being answered, with the tools, subagents, and jobs that work on it.
    ///
    /// # Errors
    ///
    /// When the session is gone.
    pub async fn interrupt(&self) -> Result<()> {
        let interrupt = Interrupt::default().with_run(true);
        let stopped = self.at.program.call_in(&self.at.handle, &interrupt);
        stopped.await.map(drop)
    }

    /// End it, and wait until it has. A session that is dropped ends too, a moment later.
    ///
    /// # Errors
    ///
    /// When the session is gone already.
    pub async fn close(self) -> Result<()> {
        self.at.program.call(&self.at.closing()).await.map(drop)
    }
}

impl At {
    fn gone(&self) -> Error {
        match self.program.is_there() {
            true => Error::Gone("it has ended".to_owned()),
            false => Error::Gone(self.program.why_over()),
        }
    }

    /// What ends it, and deletes it where nobody could go on with it.
    fn closing(&self) -> CloseSession {
        CloseSession::new(&self.handle)
            .with_end(true)
            .with_delete(!self.program.keeps())
    }

    fn interrupt(&self) {
        let method = format!("{IN_SESSION}{}", Interrupt::METHOD);
        let params = json!({"handle": self.handle, "params": Interrupt::default().with_run(true)});
        if let Ok(answer) = self.program.send(&method, params) {
            let mut interrupts = self.interrupts();
            interrupts.retain_mut(|one| matches!(one.try_recv(), Err(TryRecvError::Empty)));
            interrupts.push(answer);
        }
    }

    fn interrupts(&self) -> std::sync::MutexGuard<'_, Vec<Answering>> {
        self.interrupts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait until every interrupt that was sent has done what it does.
    async fn is_interrupted(&self) {
        std::future::poll_fn(|cx| {
            let mut interrupts = self.interrupts();
            interrupts.retain_mut(|one| one.poll_unpin(cx).is_pending());
            match interrupts.is_empty() {
                true => Poll::Ready(()),
                false => Poll::Pending,
            }
        })
        .await;
    }
}

/// A message on its way to a session.
struct Sending {
    at: Arc<At>,
    message: SendInput,
    tell: mpsc::WeakUnboundedSender<Said>,
}

impl Sending {
    /// Send it, and say in `answer` how that went.
    async fn send(self, answer: oneshot::Sender<Result<()>>) {
        let give_up = Instant::now() + TO_REST;
        let sent = loop {
            // Nobody waits for it any more, and nobody would read the answer.
            if answer.is_closed() {
                break Err(Error::Interrupted);
            }
            let sent = self.at.program.call_in(&self.at.handle, &self.message);
            match sent.await {
                // What the last run started is still being stopped.
                Err(Error::Refused {
                    code: ErrorCode::Busy,
                    ..
                }) if Instant::now() < give_up => tokio::time::sleep(NEXT_TRY).await,
                Err(error) => break Err(error),
                Ok(_) => break Ok(()),
            }
        };
        if sent.is_err()
            && let Some(tell) = self.tell.upgrade()
        {
            let _ = tell.send(Said::Unsent);
        }
        let began = sent.is_ok();
        if answer.send(sent).is_err() && began {
            // The interrupt of whoever left can have been there before the message.
            self.at.interrupt();
        }
    }
}

/// A message that is being answered. Dropping it before its end interrupts it.
#[derive(Debug)]
pub struct RunStream {
    at: Arc<At>,
    id: SessionId,
    /// What the session says, until this is over. Then the next one can have it.
    turns: Option<OwnedMutexGuard<Turns>>,
    ended: Option<Result<Finished>>,
}

impl RunStream {
    /// What happens next, or nothing once the result is there.
    ///
    /// Dropping this before it is done loses nothing, so it can be one branch of a `select!`.
    pub async fn next(&mut self) -> Option<Event> {
        while let Some(turns) = &mut self.turns {
            match turns.said.recv().await {
                Some(Said::Event(event)) => return Some(event),
                Some(Said::Over(how)) => {
                    self.is_over();
                    self.ended = Some(how);
                }
                None | Some(Said::Unsent) => {
                    self.is_over();
                    self.ended = Some(Err(self.at.gone()));
                }
            }
        }
        None
    }

    fn is_over(&mut self) {
        if let Some(mut turns) = self.turns.take() {
            turns.at_work = false;
        }
    }

    /// Wait for the result.
    ///
    /// # Errors
    ///
    /// When there is no answer, with why.
    pub async fn result(mut self) -> Result<RunResult> {
        let finished = self.finish().await?;
        Ok(RunResult {
            output: finished.text,
            usage: finished.usage,
            session: self.id.clone(),
        })
    }

    /// Stop it, with the tools, subagents, and jobs that work on it. It then ends with
    /// [`Error::Interrupted`]. One that is over stays as it is, and so does the next.
    pub fn interrupt(&self) {
        if self.turns.is_some() {
            self.at.interrupt();
        }
    }

    async fn finish(&mut self) -> Result<Finished> {
        while self.next().await.is_some() {}
        self.ended.take().unwrap_or_else(|| Err(self.at.gone()))
    }
}

impl Drop for RunStream {
    fn drop(&mut self) {
        if self.turns.is_some() {
            self.at.interrupt();
        }
    }
}

/// The `T` that an answer is, whose whole text is `text`.
fn typed<T: DeserializeOwned>(text: String, result: Option<AnswerResult>) -> Result<T> {
    let Some(result) = result else {
        return Err(Error::Failed("the answer was not checked".to_owned()));
    };
    let Some(value) = result.value.filter(|_| result.valid) else {
        return Err(Error::Misfit {
            answer: result.answer.unwrap_or(text),
            errors: result.errors,
        });
    };
    serde_json::from_value(value).map_err(|error| Error::Misfit {
        answer: text,
        errors: vec![servo_agent_protocol::AnswerError::new(
            "",
            error.to_string(),
        )],
    })
}

/// Why a run has no answer that ended for `reason`, where `problem` is the last that was heard to
/// go wrong.
fn why(reason: TurnReason, by: Option<StoppedBy>, problem: Option<String>) -> Error {
    let limit = StopKind::LIMIT;
    match (reason, by) {
        (TurnReason::Interrupted, _) => Error::Interrupted,
        (_, Some(by)) if by.kind.as_ref().is_some_and(|kind| kind.as_str() == limit) => {
            Error::Limit(by.reason)
        }
        (_, Some(by)) => Error::Failed(by.reason),
        (_, None) => {
            Error::Failed(problem.unwrap_or_else(|| "the model gave no answer".to_owned()))
        }
    }
}

/// How deep one type is written into another. More than any that is not made to be so.
const DEEPEST: usize = 16;

/// `schema` with every object written out in one place. A type that is written into another, as
/// with `serde`'s `tag` and `flatten`, leaves the fields of one object in two schemas, and each
/// would forbid those of the other once it is [strict].
fn plain(schema: Map<String, Value>) -> Map<String, Value> {
    let defined = match schema.get("$defs") {
        Some(Value::Object(defined)) => defined.clone(),
        _ => Map::new(),
    };
    in_one_place(schema, &defined, 0)
}

fn in_one_place(
    mut schema: Map<String, Value>,
    defined: &Map<String, Value>,
    depth: usize,
) -> Map<String, Value> {
    if depth > DEEPEST {
        return schema;
    }
    if schema.contains_key("properties")
        && let Some(Value::String(to)) = schema.get("$ref")
        && let Some(Value::Object(there)) = to
            .strip_prefix("#/$defs/")
            .and_then(|name| defined.get(name))
    {
        let there = there.clone();
        schema.remove("$ref");
        schema = both(there, schema);
        return in_one_place(schema, defined, depth + 1);
    }
    let of_many = ["oneOf", "anyOf"]
        .into_iter()
        .find(|key| schema.contains_key(*key));
    if let Some(key) = of_many
        && schema.contains_key("properties")
        && let Some(Value::Array(many)) = schema.remove(key)
    {
        let own = [
            "properties",
            "required",
            "type",
            "additionalProperties",
            "unevaluatedProperties",
        ]
        .into_iter()
        .filter_map(|key| Some((key.to_owned(), schema.remove(key)?)))
        .collect::<Map<_, _>>();
        let many = many.into_iter().map(|one| match one {
            Value::Object(one) => {
                Value::Object(in_one_place(both(one, own.clone()), defined, depth + 1))
            }
            other => other,
        });
        schema.insert(key.to_owned(), many.collect());
        return schema;
    }
    for (key, value) in &mut schema {
        match (key.as_str(), value) {
            ("properties" | "$defs", Value::Object(named)) => {
                for value in named.values_mut() {
                    make(value, |it| in_one_place(it, defined, depth));
                }
            }
            ("oneOf" | "anyOf" | "allOf" | "prefixItems", Value::Array(items)) => {
                for value in items {
                    make(value, |it| in_one_place(it, defined, depth));
                }
            }
            ("items" | "additionalProperties", value) => {
                make(value, |it| in_one_place(it, defined, depth));
            }
            _ => {}
        }
    }
    schema
}

/// The object that has the fields of `one` and of `other`, whose words win.
fn both(mut one: Map<String, Value>, other: Map<String, Value>) -> Map<String, Value> {
    for (key, value) in other {
        match (one.get_mut(&key), value) {
            (Some(Value::Object(there)), Value::Object(more)) if key == "properties" => {
                there.extend(more);
            }
            (Some(Value::Array(there)), Value::Array(more)) if key == "required" => {
                there.extend(more);
            }
            (_, value) => {
                one.insert(key, value);
            }
        }
    }
    one
}

/// The formats of text that providers know.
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
    schema.remove("title");
    tell_limits(&mut schema);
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

/// Say in words what a number may be, in place of a rule that some providers refuse. What its
/// type allows anyway is left out.
fn tell_limits(schema: &mut Map<String, Value>) {
    let usual = match schema.get("format").and_then(Value::as_str) {
        Some("uint8") => [Some(0), Some(i64::from(u8::MAX))],
        Some("uint16") => [Some(0), Some(i64::from(u16::MAX))],
        Some("int8") => [Some(i64::from(i8::MIN)), Some(i64::from(i8::MAX))],
        Some("int16") => [Some(i64::from(i16::MIN)), Some(i64::from(i16::MAX))],
        Some(format) if format.starts_with("uint") => [Some(0), None],
        _ => [None, None],
    };
    let rules = [("minimum", "at least"), ("maximum", "at most")];
    let told = rules
        .into_iter()
        .zip(usual)
        .filter_map(|((rule, words), usual)| {
            let limit = schema.remove(rule)?;
            (limit.as_i64() != usual || usual.is_none()).then(|| format!("{words} {limit}"))
        });
    let told: Vec<_> = told.collect();
    if told.is_empty() {
        return;
    }
    let about = schema.get("description").and_then(Value::as_str);
    let about = about.map(|about| format!("{about} ")).unwrap_or_default();
    let about = format!("{about}({})", told.join(", "));
    schema.insert("description".to_owned(), json!(about));
}

fn make_strict(value: &mut Value) {
    make(value, strict);
}

/// Change the schema `value` by `change`, when it is more than yes or no.
fn make(value: &mut Value, change: impl FnOnce(Map<String, Value>) -> Map<String, Value>) {
    if let Value::Object(inner) = value {
        *inner = change(std::mem::take(inner));
    }
}

/// Does what a session asks of this program.
struct Serving {
    program: std::sync::Weak<Program>,
    handle: String,
    with: With,
    /// What stops each tool that runs, by the number of its call.
    running: Arc<Mutex<BTreeMap<u64, CancellationToken>>>,
    /// What ends the handler of each question that is up, by the ID of the question.
    asking: Mutex<BTreeMap<String, AbortHandle>>,
    tell: mpsc::UnboundedSender<Said>,
    /// The text of the last whole reply of this run.
    answer: String,
    /// The last thing that went wrong in this run.
    problem: Option<String>,
    /// What the session had used when the last run ended.
    spent: Spent,
}

impl Serving {
    async fn serve(mut self, mut heard: mpsc::UnboundedReceiver<Heard>) {
        while let Some(heard) = heard.recv().await {
            match heard {
                Heard::Event(event) => self.event(*event).await,
                Heard::Run(id, asked) => self.run(id, asked),
                Heard::Hook(id, asked) => self.hook(id, asked),
                Heard::Cancel(call) => {
                    if let Some(cancel) = self.running().get(&call) {
                        cancel.cancel();
                    }
                }
                Heard::Ended(problem) => {
                    let problem = problem.map(|it| it.message).or(self.problem.take());
                    if let Some(problem) = problem {
                        let _ = self.tell.send(Said::Over(Err(Error::Gone(problem))));
                    }
                    break;
                }
            }
        }
        // Nobody waits for what they return.
        self.asks_nothing();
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

    /// Ask a hook, until it is cancelled.
    fn hook(&self, id: Value, asked: RunHook) {
        let (number, cancel) = (asked.call, CancellationToken::new());
        self.running().insert(number, cancel.clone());
        let (hooks, context) = (self.with.hooks.clone(), self.with.context.clone());
        let (program, running) = (self.program.clone(), Arc::clone(&self.running));
        tokio::spawn(async move {
            let answer = outcome(async move { hooks.answer(asked, context).await });
            let answer = tokio::select! {
                answer = answer => answer.flatten(),
                () = cancel.cancelled() => None,
            };
            let mut running = running.lock().unwrap_or_else(PoisonError::into_inner);
            running.remove(&number);
            match (program.upgrade(), answer) {
                (Some(program), Some(answer)) => program.answer(&id, json!(answer)),
                (Some(program), None) => program.refuse(&id, "the hook failed"),
                (None, _) => {}
            }
        });
    }

    /// What the session and all below it used so far, when that is known.
    async fn spending(&self) -> Option<Spent> {
        let program = self.program.upgrade()?;
        let all = ReadSpending::default();
        let spent = program.call_in(&self.handle, &all).await.ok()?;
        Some(Spent::of(&spent.report?))
    }

    /// The run is over. Say so once the program knows what it used, and its hook is done.
    async fn ends(&mut self, how: Result<Option<AnswerResult>>) {
        self.asks_nothing();
        let text = std::mem::take(&mut self.answer);
        self.problem = None;
        let now = self.spending().await.unwrap_or(self.spent);
        let usage = now.since(std::mem::replace(&mut self.spent, now));
        let output = match &how {
            Ok(_) => Ok(text.clone()),
            Err(error) => Err(error.clone()),
        };
        let (hooks, context) = (self.with.hooks.clone(), self.with.context.clone());
        let at = RunEnd::new(output, usage, context);
        // One that panics is over too, and one that takes longer than Servo waits for the others.
        let ended = outcome(async move { hooks.ended(at).await });
        let _ = tokio::time::timeout(TO_HOOK, ended).await;
        let _ = self.tell.send(Said::Over(how.map(|result| Finished {
            text,
            result,
            usage,
        })));
    }

    /// Nothing that was asked is waited for any more.
    fn asks_nothing(&self) {
        let asking = std::mem::take(&mut *self.asking());
        asking.values().for_each(AbortHandle::abort);
    }

    fn asking(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, AbortHandle>> {
        self.asking.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The question `id` is answered, or taken back.
    fn is_settled(&self, id: &str) {
        if let Some(handler) = self.asking().remove(id) {
            handler.abort();
        }
    }

    async fn event(&mut self, event: EventPayload) {
        match event {
            EventPayload::PermissionResolved { permission_id, .. } => {
                self.is_settled(permission_id.as_str());
            }
            EventPayload::QuestionResolved { question_id, .. } => {
                self.is_settled(question_id.as_str());
            }
            EventPayload::Transient(TransientPayload::ModelDelta {
                text, reasoning, ..
            }) => {
                self.tells(reasoning.filter(|it| !it.is_empty()).map(Event::Thinking));
                self.tells(text.filter(|it| !it.is_empty()).map(Event::Text));
            }
            EventPayload::ModelRetry { .. } => self.tells(Some(Event::Again)),
            EventPayload::ModelError { message, .. } => {
                self.problem = Some(message);
            }
            EventPayload::ModelResponse { blocks, .. } => {
                let texts = blocks.into_iter().filter_map(|block| match block {
                    AssistantBlock::Text(block) => Some(block.text),
                    _ => None,
                });
                self.answer = texts.collect();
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
                let problem = self.problem.take();
                let how = match reason {
                    TurnReason::Completed => Ok(result),
                    reason => Err(why(reason, stopped_by, problem)),
                };
                self.ends(how).await;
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
                self.replies(permission_id.to_string(), async move {
                    let decided = match handler {
                        // One that panics did not say yes.
                        Some(handler) => outcome(async move { handler(asked).await })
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
                steps,
                ..
            } => {
                let context = self.with.context.clone();
                let ask = move |text, choices, multiple| Question {
                    text,
                    choices,
                    multiple,
                    context: context.clone(),
                };
                let handler = self.with.handlers.question.clone();
                self.replies(question_id.to_string(), async move {
                    let reply = if steps.is_empty() {
                        answered(handler.as_ref(), ask(question, choices, multiple)).await
                    } else {
                        // One after the other, as a person is asked.
                        let mut replies = Vec::new();
                        for step in steps {
                            let asked = ask(step.question, step.choices, step.multiple);
                            replies.push(answered(handler.as_ref(), asked).await);
                        }
                        together(replies)
                    };
                    Answered::Question { question_id, reply }
                });
            }
            EventPayload::ApprovalRequested { approval_id, .. } => {
                self.replies(approval_id.to_string(), async move {
                    Answered::Approval {
                        approval_id,
                        decision: servo_agent_protocol::ApprovalDecision::Deny,
                    }
                });
            }
            EventPayload::GrantRequested { grant_id, .. } => {
                self.replies(grant_id.to_string(), async move {
                    Answered::Grant {
                        grant_id,
                        decision: servo_agent_protocol::GrantDecision::Deny,
                    }
                });
            }
            _ => {}
        }
    }

    /// Answer the question `id` with what comes of `answer`.
    fn replies(&self, id: String, answer: impl Future<Output = Answered> + Send + 'static) {
        let (program, handle) = (self.program.clone(), self.handle.clone());
        let replying = tokio::spawn(async move {
            let answer = answer.await;
            let Some(program) = program.upgrade() else {
                return;
            };
            let taken = program.call_in(&handle, &answer).await;
            // One that was answered or taken back meanwhile is refused, and so is this then. Any
            // other must not be waited for.
            if taken.is_err()
                && let Answered::Question { question_id, .. } = answer
            {
                let none = Answered::Question {
                    question_id,
                    reply: QuestionReply::Unavailable,
                };
                let _ = program.call_in(&handle, &none).await;
            }
        });
        self.asking().insert(id, replying.abort_handle());
    }
}

/// What `handler` says to `asked`. There is no answer without one, or from one that panics.
async fn answered(handler: Option<&OnQuestion>, asked: Question) -> QuestionReply {
    let Some(handler) = handler.cloned() else {
        return QuestionReply::Unavailable;
    };
    let (offered, multiple) = (asked.choices.clone(), asked.multiple);
    let reply = outcome(async move { handler(asked).await }).await;
    reply.map_or(QuestionReply::Unavailable, |reply| {
        reply.wire(&offered, multiple)
    })
}

/// The answer to questions that were asked together, from that to each. It is one as soon as
/// one of them has an answer.
fn together(replies: Vec<QuestionReply>) -> QuestionReply {
    let is_answer = |reply: &QuestionReply| {
        !matches!(reply, QuestionReply::Declined | QuestionReply::Unavailable)
    };
    if replies.iter().any(is_answer) {
        let replies = replies.into_iter();
        return QuestionReply::AnsweredSteps(
            replies.map(|reply| Some(reply).filter(is_answer)).collect(),
        );
    }
    match replies.contains(&QuestionReply::Declined) {
        true => QuestionReply::Declined,
        false => QuestionReply::Unavailable,
    }
}

/// What comes of `handler`, or nothing when it panics.
async fn outcome<T>(handler: impl Future<Output = T>) -> Option<T> {
    AssertUnwindSafe(handler).catch_unwind().await.ok()
}

#[cfg(test)]
mod tests;
