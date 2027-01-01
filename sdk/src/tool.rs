//! The commands that run in the developer's own program.

use std::any::Any;
use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use schemars::JsonSchema;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use servo_agent_protocol::connection::{CommandDone, RunCommand};
use servo_agent_protocol::rpc::DescribedTool;

/// How long a function that was told to stop may still take.
const TO_STOP: Duration = Duration::from_secs(2);

/// What the program keeps with a session, which its tools get and the model never sees.
pub(super) type Context = Arc<dyn Any + Send + Sync>;

type Run = Arc<dyn Fn(Map<String, Value>, Call) -> BoxFuture<'static, CommandDone> + Send + Sync>;

/// One call of a [`Tool`], for a function that wants more than its arguments.
#[derive(Clone)]
pub struct Call {
    pub(super) context: Option<Context>,
    pub(super) cancel: CancellationToken,
}

impl fmt::Debug for Call {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Call").finish_non_exhaustive()
    }
}

impl Call {
    /// What the session was given as its [context](super::Start::context), when that is a `C`.
    ///
    /// This is where the identity of a user belongs: an argument is written by the model, and
    /// so by whoever writes to it.
    #[must_use]
    pub fn context<C: Any + Send + Sync>(&self) -> Option<Arc<C>> {
        self.context.clone()?.downcast().ok()
    }

    /// Wait until the call is to stop: the run was interrupted, or the call took too long. The
    /// function is dropped a moment later.
    pub async fn cancelled(&self) {
        self.cancel.cancelled().await;
    }
}

/// A function that a [`Tool`] runs: `async fn(Args) -> Result<T, E>`, or the same with a
/// [`Call`] as its second argument.
pub trait Handler<Args, Marker>: Send + Sync + 'static {
    /// Start it.
    fn start(&self, args: Args, call: Call) -> BoxFuture<'static, Result<String, String>>;
}

/// Marks a [`Handler`] that takes only its arguments.
#[derive(Debug)]
pub struct WithArgs<Output>(PhantomData<Output>);

/// Marks a [`Handler`] that takes the [`Call`] too.
#[derive(Debug)]
pub struct WithCall<Output>(PhantomData<Output>);

impl<F, Args, Fut, T, E> Handler<Args, WithArgs<(Fut, T, E)>> for F
where
    F: Fn(Args) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<T, E>> + Send + 'static,
    T: Serialize,
    E: fmt::Display,
{
    fn start(&self, args: Args, _call: Call) -> BoxFuture<'static, Result<String, String>> {
        let running = self(args);
        Box::pin(async move { printed(running.await) })
    }
}

impl<F, Args, Fut, T, E> Handler<Args, WithCall<(Fut, T, E)>> for F
where
    F: Fn(Args, Call) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<T, E>> + Send + 'static,
    T: Serialize,
    E: fmt::Display,
{
    fn start(&self, args: Args, call: Call) -> BoxFuture<'static, Result<String, String>> {
        let running = self(args, call);
        Box::pin(async move { printed(running.await) })
    }
}

/// What the model reads of what a function returned: text as it is, and anything else as JSON.
fn printed<T: Serialize, E: fmt::Display>(returned: Result<T, E>) -> Result<String, String> {
    match returned.map(|value| serde_json::to_value(value)) {
        Ok(Ok(Value::Null)) => Ok(String::new()),
        Ok(Ok(Value::String(text))) => Ok(text),
        Ok(Ok(value)) => Ok(value.to_string()),
        Ok(Err(error)) => Err(format!("the result could not be written as JSON: {error}")),
        Err(error) => Err(error.to_string()),
    }
}

/// A command of the model's that runs in this program.
///
/// It runs with everything that this program can do, whatever the model's own commands can
/// reach. The model writes the arguments, and whoever writes to the agent can talk it into
/// any of them.
#[derive(Clone)]
pub struct Tool {
    told: DescribedTool,
    run: Option<Run>,
    below: BTreeMap<String, Run>,
}

impl fmt::Debug for Tool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tool")
            .field("told", &self.told)
            .finish_non_exhaustive()
    }
}

impl Tool {
    /// The command `name`, which is `about` something and runs `handler`.
    ///
    /// The model writes `name --flag value`. The flags are the fields of `Args`, with their
    /// doc comments. What the handler returns is printed: text as it is, the rest as JSON. The
    /// text of an error goes to the model too, so it should hold nothing that the user may not
    /// read.
    #[must_use]
    pub fn new<Args, Marker>(
        name: impl Into<String>,
        about: impl Into<String>,
        handler: impl Handler<Args, Marker>,
    ) -> Self
    where
        Args: DeserializeOwned + JsonSchema + Send + 'static,
    {
        Self {
            told: DescribedTool::new(name, about).with_input(input_of::<Args>()),
            run: Some(run_of(handler)),
            below: BTreeMap::new(),
        }
    }

    /// The command `name`, which only has [subcommands](Self::subtool).
    #[must_use]
    pub fn group(name: impl Into<String>, about: impl Into<String>) -> Self {
        Self {
            told: DescribedTool::new(name, about),
            run: None,
            below: BTreeMap::new(),
        }
    }

    /// Add the subcommand `name` to a [`group`](Self::group), as [`new`](Self::new) makes a
    /// command.
    #[must_use]
    pub fn subtool<Args, Marker>(
        self,
        name: impl Into<String>,
        about: impl Into<String>,
        handler: impl Handler<Args, Marker>,
    ) -> Self
    where
        Args: DeserializeOwned + JsonSchema + Send + 'static,
    {
        self.with_subtool(Self::new(name, about, handler))
    }

    /// Add `subtool`, such as one that [asks](Self::ask), under its own name.
    #[must_use]
    pub fn with_subtool(mut self, mut subtool: Self) -> Self {
        subtool.told.asks |= self.told.asks;
        if let Some(run) = subtool.run {
            self.below.insert(subtool.told.name.clone(), run);
        }
        self.told.subtools.push(subtool.told);
        self
    }

    /// Ask the permission handler before each call. On a [`group`](Self::group) this holds for
    /// all of its subcommands, whenever they are added.
    #[must_use]
    pub fn ask(mut self) -> Self {
        self.told.asks = true;
        for subtool in &mut self.told.subtools {
            subtool.asks = true;
        }
        self
    }

    pub(super) fn told(&self) -> &DescribedTool {
        &self.told
    }

    /// Whether `other` is a clone of it.
    pub(super) fn is(&self, other: &Self) -> bool {
        let is_same = |one: Option<&Run>, other: Option<&Run>| match (one, other) {
            (Some(one), Some(other)) => Arc::ptr_eq(one, other),
            (None, None) => true,
            _ => false,
        };
        let mut below = self.below.iter();
        self.told == other.told
            && is_same(self.run.as_ref(), other.run.as_ref())
            && below.all(|(name, run)| is_same(Some(run), other.below.get(name)))
    }

    fn run_of(&self, subcommand: Option<&str>) -> Option<&Run> {
        match subcommand {
            None => self.run.as_ref(),
            Some(name) => self.below.get(name),
        }
    }
}

fn run_of<Args, Marker>(handler: impl Handler<Args, Marker>) -> Run
where
    Args: DeserializeOwned + Send + 'static,
{
    Arc::new(move |arguments, call| match read::<Args>(arguments) {
        Ok(args) => {
            let running = handler.start(args, call);
            Box::pin(async move {
                match running.await {
                    Ok(text) => CommandDone::new(text),
                    Err(text) => CommandDone::failed(text),
                }
            })
        }
        Err(error) => {
            let problem = format!("the arguments do not fit: {error}");
            Box::pin(async move { CommandDone::failed(problem) })
        }
    })
}

fn read<Args: DeserializeOwned>(arguments: Map<String, Value>) -> serde_json::Result<Args> {
    let is_empty = arguments.is_empty();
    serde_json::from_value(Value::Object(arguments)).or_else(|error| match is_empty {
        // `()` takes nothing, and is not written as an object.
        true => serde_json::from_value(Value::Null).map_err(|_| error),
        false => Err(error),
    })
}

/// The schema of `T`, without what only names the Rust type.
pub(super) fn schema_of<T: JsonSchema>() -> Map<String, Value> {
    let schema = schemars::SchemaGenerator::default().into_root_schema_for::<T>();
    let mut schema = match schema.to_value() {
        Value::Object(schema) => schema,
        _ => Map::new(),
    };
    schema.remove("$schema");
    schema.remove("title");
    schema
}

/// The same for the arguments of a tool, which can be none, as `()` is.
fn input_of<Args: JsonSchema>() -> Map<String, Value> {
    let schema = schema_of::<Args>();
    match schema.get("type").and_then(Value::as_str) {
        Some("null") => Map::new(),
        _ => schema,
    }
}

/// Run what `asked` names among `tools`, and stop it when `call` is cancelled.
pub(super) async fn run(tools: &[Tool], asked: RunCommand, call: Call) -> CommandDone {
    let tool = tools.iter().find(|tool| tool.told.name == asked.command);
    let run = tool.and_then(|tool| tool.run_of(asked.subcommand.as_deref()));
    let Some(run) = run else {
        return CommandDone::failed("this program has no such tool");
    };
    let cancel = call.cancel.clone();
    // A task of its own, so that a panic ends only this call.
    let run = Arc::clone(run);
    let mut running = tokio::spawn(async move { run(asked.arguments, call).await });
    let ended = tokio::select! {
        ended = &mut running => Some(ended),
        () = cancel.cancelled() => None,
    };
    let ended = match ended {
        Some(ended) => ended,
        None => match tokio::time::timeout(TO_STOP, &mut running).await {
            Ok(ended) => ended,
            Err(_) => {
                running.abort();
                return CommandDone::failed("it was stopped");
            }
        },
    };
    // The details are in what the panic wrote to this program's own error output.
    ended.unwrap_or_else(|_| CommandDone::failed("the tool failed"))
}

#[cfg(test)]
mod tests;
