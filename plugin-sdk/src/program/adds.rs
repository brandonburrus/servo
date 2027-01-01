//! What a plugin adds to its session.

use std::fmt::{self, Display};
use std::ops::Deref;
use std::sync::Arc;

use futures::future::BoxFuture;
use schemars::JsonSchema;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::provider::Provider;
use super::sandbox::{Inside, Sandbox};
use super::session::Session;
use crate::Result;
use crate::protocol::arguments::{input_of, read};
use crate::protocol::connection::{CommandDone, HookAnswer, HookAt, RunCommand, RunHook};
use crate::protocol::plugins::{
    ActOnCanvas, CanvasResult, Done, FillPrompt, JoinSession, OfferedAction, OfferedCanvas,
    OfferedCommand, Pick, PickRow, RunSlashCommand, ShowPage, ShowText, StartCanvas, StopCanvas,
};
use crate::protocol::rpc::{DescribedHook, DescribedTool};

type Answer<T> = std::result::Result<T, String>;
/// A function of the plugin, which takes JSON and the context `C`.
type Run<C, T> = Arc<dyn Fn(Map<String, Value>, C) -> BoxFuture<'static, Answer<T>> + Send + Sync>;
type Hook<At, T> = Arc<dyn Fn(At, HookContext) -> BoxFuture<'static, Answer<T>> + Send + Sync>;

fn words(error: impl Display) -> String {
    error.to_string()
}

fn run_of<Args, C, Fut, T, E>(run: impl Fn(Args, C) -> Fut + Send + Sync + 'static) -> Run<C, Value>
where
    Args: DeserializeOwned,
    Fut: Future<Output = std::result::Result<T, E>> + Send + 'static,
    T: Serialize,
    E: Display,
{
    Arc::new(move |arguments, context| match read::<Args>(arguments) {
        Ok(args) => {
            let running = run(args, context);
            Box::pin(async move {
                let value = running.await.map_err(words)?;
                serde_json::to_value(value).map_err(words)
            })
        }
        Err(error) => {
            let why = format!("the arguments do not fit: {error}");
            Box::pin(async move { Err(why) })
        }
    })
}

/// What a function of the plugin gets beside its arguments.
///
/// When a call is stopped, its function is dropped where it waits.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ToolContext {
    pub session: Session,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct HookContext {
    pub session: Session,
    /// Whether it is about an agent that the session started.
    pub subagent: bool,
}

/// A command in the model's shell.
#[derive(Clone)]
pub struct Tool {
    told: DescribedTool,
    run: Option<Run<ToolContext, Value>>,
    below: Vec<Self>,
}

impl fmt::Debug for Tool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut tool = f.debug_struct("Tool");
        tool.field("told", &self.told).finish_non_exhaustive()
    }
}

impl Tool {
    /// The command `name`, which `run` answers.
    ///
    /// The fields of `Args` are its flags, with their doc comments. What `run` returns is what
    /// the model reads: text as it is, and the rest as JSON. `about` is one line for the list of
    /// commands, and the rest of it for `--help`.
    #[must_use]
    pub fn new<Args, Fut, T, E>(
        name: impl Into<String>,
        about: impl Into<String>,
        run: impl Fn(Args, ToolContext) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Args: DeserializeOwned + JsonSchema,
        Fut: Future<Output = std::result::Result<T, E>> + Send + 'static,
        T: Serialize,
        E: Display,
    {
        Self {
            told: DescribedTool::new(name, about).with_input(input_of::<Args>()),
            run: Some(run_of(run)),
            below: Vec::new(),
        }
    }

    /// The command `name`, which only has the subcommands `tools`.
    #[must_use]
    pub fn group(
        name: impl Into<String>,
        about: impl Into<String>,
        tools: impl IntoIterator<Item = Self>,
    ) -> Self {
        let below: Vec<Self> = tools.into_iter().collect();
        let mut told = DescribedTool::new(name, about);
        told.subtools = below.iter().map(|tool| tool.told.clone()).collect();
        let run = None;
        Self { told, run, below }
    }

    /// It changes nothing, so nobody is asked about it and a read-only session has it too.
    #[must_use]
    pub fn reads_only(mut self) -> Self {
        self.told.reads = true;
        self
    }

    /// Ask the person before each call, whatever the permissions say.
    #[must_use]
    pub fn asks(mut self) -> Self {
        self.told.asks = true;
        self
    }
}

/// A line of the shell that is about to run.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ToolCall {
    pub line: String,
    /// What it does, in the model's words.
    pub about: String,
}

/// What a line of the shell printed.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ToolResult {
    pub line: String,
    pub text: String,
    /// Absent for one that was stopped.
    pub exit_code: Option<i32>,
}

/// A request that is about to go to the model.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ModelRequest {
    /// As `provider/model`.
    pub model: String,
    pub messages: u64,
}

/// What becomes of a line that is about to run.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Before {
    Run,
    /// Run this line instead.
    Change(String),
    /// Do not run it, with the reason for the model.
    Refuse(String),
}

/// A command that the person types.
#[derive(Clone)]
pub struct SlashCommand {
    offered: OfferedCommand,
    run: Arc<dyn Fn(String, CommandContext) -> BoxFuture<'static, Answer<Value>> + Send + Sync>,
}

impl fmt::Debug for SlashCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut command = f.debug_struct("SlashCommand");
        command
            .field("offered", &self.offered)
            .finish_non_exhaustive()
    }
}

impl SlashCommand {
    /// `/name`, which `run` answers. It gets what was typed after the name, and text that it
    /// returns is printed as Markdown.
    #[must_use]
    pub fn new<Fut, T, E>(
        name: impl Into<String>,
        about: impl Into<String>,
        run: impl Fn(String, CommandContext) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = std::result::Result<T, E>> + Send + 'static,
        T: Serialize,
        E: Display,
    {
        Self {
            offered: filled!(OfferedCommand {
                name: name.into(),
                about: about.into(),
                usage: None,
            }),
            run: Arc::new(move |args, context| {
                let running = run(args, context);
                Box::pin(async move {
                    let value = running.await.map_err(words)?;
                    serde_json::to_value(value).map_err(words)
                })
            }),
        }
    }

    /// The arguments that it takes, such as `[branch]`.
    #[must_use]
    pub fn usage(mut self, usage: impl Into<String>) -> Self {
        self.offered.usage = Some(usage.into());
        self
    }
}

/// What a slash command gets, with what it can do where it was typed.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct CommandContext {
    pub session: Session,
    call: u64,
}

impl CommandContext {
    /// Print Markdown below the command.
    ///
    /// # Errors
    ///
    /// As [`Session::send`].
    pub async fn print(&self, text: impl Into<String>) -> Result<()> {
        let (call, text) = (self.call, text.into());
        let asked = filled!(ShowText { call, text });
        self.session.connection().ask(asked).await?;
        Ok(())
    }

    /// Put text into the message field.
    ///
    /// # Errors
    ///
    /// As [`Session::send`].
    pub async fn fill(&self, text: impl Into<String>) -> Result<()> {
        let (call, text) = (self.call, text.into());
        let asked = filled!(FillPrompt { call, text });
        self.session.connection().ask(asked).await?;
        Ok(())
    }

    /// Have the person choose one of a list. Returns which, counted from 0.
    ///
    /// # Errors
    ///
    /// As [`Session::send`].
    pub async fn pick(
        &self,
        title: impl Into<String>,
        items: Vec<PickRow>,
    ) -> Result<Option<usize>> {
        let (call, title) = (self.call, title.into());
        let asked = filled!(Pick { call, title, items });
        Ok(self.session.connection().ask(asked).await?.index)
    }

    /// Show a page of text until the person closes it.
    ///
    /// # Errors
    ///
    /// As [`Session::send`].
    pub async fn page(&self, title: impl Into<String>, text: impl Into<String>) -> Result<()> {
        let (call, title, text) = (self.call, title.into(), text.into());
        let asked = filled!(ShowPage { call, title, text });
        self.session.connection().ask(asked).await?;
        Ok(())
    }
}

/// What a function of a canvas gets.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct CanvasContext {
    pub session: Session,
    /// The name of the canvas that it is about.
    pub canvas: String,
}

impl CanvasContext {
    /// Give the page other data.
    ///
    /// # Errors
    ///
    /// As [`Session::send`].
    pub async fn update(&self, data: impl Serialize) -> Result<()> {
        self.session.update_canvas(&self.canvas, data).await
    }

    /// # Errors
    ///
    /// As [`Session::send`].
    pub async fn close(&self) -> Result<()> {
        self.session.close_canvas(&self.canvas).await
    }
}

/// Where a server of the plugin has the page of a canvas.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Address {
    /// It starts with `http://127.0.0.1:` or `http://localhost:`.
    pub url: String,
    /// What the tab says from now on.
    pub title: Option<String>,
}

impl Address {
    #[must_use]
    pub fn new(url: impl Into<String>) -> Self {
        let url = url.into();
        Self { url, title: None }
    }

    #[must_use]
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }
}

/// A page beside the conversation, in the Servo app and the web interface.
#[derive(Clone)]
pub struct Canvas {
    offered: OfferedCanvas,
    open: Run<CanvasContext, CanvasResult>,
    close: Option<Arc<dyn Fn(CanvasContext) -> BoxFuture<'static, ()> + Send + Sync>>,
    actions: Vec<Run<CanvasContext, Value>>,
}

impl fmt::Debug for Canvas {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut canvas = f.debug_struct("Canvas");
        canvas
            .field("offered", &self.offered)
            .finish_non_exhaustive()
    }
}

impl Canvas {
    /// One whose page is `page` in the folder of the plugin: a folder with an `index.html`, or
    /// an HTML file. What `open` returns is `servo.data` there.
    #[must_use]
    pub fn with_page<Args, Fut, T, E>(
        name: impl Into<String>,
        about: impl Into<String>,
        page: impl Into<String>,
        open: impl Fn(Args, CanvasContext) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Args: DeserializeOwned + JsonSchema,
        Fut: Future<Output = std::result::Result<T, E>> + Send + 'static,
        T: Serialize,
        E: Display,
    {
        let open = run_of(open);
        let mut canvas = Self::made::<Args>(
            name,
            about,
            Arc::new(move |input, context| {
                let opened = open(input, context);
                Box::pin(async move {
                    let result = opened.await?;
                    let answer = filled!(CanvasResult { result });
                    Ok(answer)
                })
            }),
        );
        canvas.offered.page = page.into();
        canvas
    }

    /// One whose page comes from a server of the plugin on this computer. `open` returns where
    /// that is, and is called again with the same input after a restart.
    #[must_use]
    pub fn with_server<Args, Fut, E>(
        name: impl Into<String>,
        about: impl Into<String>,
        open: impl Fn(Args, CanvasContext) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Args: DeserializeOwned + JsonSchema,
        Fut: Future<Output = std::result::Result<Address, E>> + Send + 'static,
        E: Display + 'static,
    {
        Self::made::<Args>(
            name,
            about,
            Arc::new(move |input, context| {
                let opened = read::<Args>(input).map(|input| open(input, context));
                Box::pin(async move {
                    let Address { url, title } = opened.map_err(words)?.await.map_err(words)?;
                    let address = Some(url);
                    Ok(filled!(CanvasResult { address, title }))
                })
            }),
        )
    }

    fn made<Args: JsonSchema>(
        name: impl Into<String>,
        about: impl Into<String>,
        open: Run<CanvasContext, CanvasResult>,
    ) -> Self {
        let name = name.into();
        let offered = filled!(OfferedCanvas {
            title: name.clone(),
            name,
            about: about.into(),
            input: input_of::<Args>()
        });
        Self {
            offered,
            open,
            close: None,
            actions: Vec::new(),
        }
    }

    /// The icon of its tab, by its name in <https://lucide.dev/icons>, such as `rocket`. The app
    /// has some three hundred of them, and its usual one for any other name.
    #[must_use]
    pub fn icon(mut self, icon: impl Into<String>) -> Self {
        self.offered.icon = Some(icon.into());
        self
    }

    /// What its tab says.
    #[must_use]
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.offered.title = title.into();
        self
    }

    /// Call `close` when its tab was closed.
    #[must_use]
    pub fn on_close<Fut>(
        mut self,
        close: impl Fn(CanvasContext) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.close = Some(Arc::new(move |context| Box::pin(close(context))));
        self
    }

    /// Something that the page does with `servo.call`, and the model with `canvas do`.
    #[must_use]
    pub fn action<Args, Fut, T, E>(
        self,
        name: impl Into<String>,
        about: impl Into<String>,
        run: impl Fn(Args, CanvasContext) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Args: DeserializeOwned + JsonSchema,
        Fut: Future<Output = std::result::Result<T, E>> + Send + 'static,
        T: Serialize,
        E: Display,
    {
        self.with_action::<Args>(name.into(), about.into(), false, run_of(run))
    }

    /// An [`action`](Self::action) that changes nothing, so that the model's use of it is not
    /// asked about.
    #[must_use]
    pub fn reading_action<Args, Fut, T, E>(
        self,
        name: impl Into<String>,
        about: impl Into<String>,
        run: impl Fn(Args, CanvasContext) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Args: DeserializeOwned + JsonSchema,
        Fut: Future<Output = std::result::Result<T, E>> + Send + 'static,
        T: Serialize,
        E: Display,
    {
        self.with_action::<Args>(name.into(), about.into(), true, run_of(run))
    }

    fn with_action<Args: JsonSchema>(
        mut self,
        name: String,
        about: String,
        reads: bool,
        run: Run<CanvasContext, Value>,
    ) -> Self {
        let input = input_of::<Args>();
        self.offered.actions.push(filled!(OfferedAction {
            name,
            about,
            input,
            reads,
        }));
        self.actions.push(run);
        self
    }
}

/// What a plugin adds to its session, for [`join_session`](super::join_session).
#[derive(Debug, Default)]
pub struct PluginBuilder {
    about: String,
    prompt: Option<String>,
    plugin: Plugin,
}

/// Its functions.
#[derive(Default)]
pub(super) struct Plugin {
    tools: Vec<Tool>,
    before: Option<Hook<ToolCall, Before>>,
    after: Option<Hook<ToolResult, Option<String>>>,
    model: Option<Hook<ModelRequest, Option<String>>>,
    commands: Vec<SlashCommand>,
    canvases: Vec<Canvas>,
    providers: Vec<Provider>,
    sandboxes: Vec<Sandbox>,
    pub(super) inside: Inside,
}

impl fmt::Debug for Plugin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plugin")
            .field("tools", &self.tools)
            .field("hooks", &self.hooks())
            .field("commands", &self.commands)
            .field("canvases", &self.canvases)
            .field("providers", &self.providers)
            .field("sandboxes", &self.sandboxes)
            .finish()
    }
}

fn hook<At, Fut, T, E>(run: impl Fn(At, HookContext) -> Fut + Send + Sync + 'static) -> Hook<At, T>
where
    Fut: Future<Output = std::result::Result<T, E>> + Send + 'static,
    E: Display,
{
    Arc::new(move |at, context| {
        let running = run(at, context);
        Box::pin(async move { running.await.map_err(words) })
    })
}

impl PluginBuilder {
    /// A plugin that is for what `about` says in one line. Its name is in its `package.json`.
    #[must_use]
    pub fn new(about: impl Into<String>) -> Self {
        Self {
            about: about.into(),
            ..Self::default()
        }
    }

    /// What the model reads about the plugin at the start of each session.
    #[must_use]
    pub fn prompt(mut self, prompt: impl Into<String>) -> Self {
        self.prompt = Some(prompt.into());
        self
    }

    #[must_use]
    pub fn tool(mut self, tool: Tool) -> Self {
        self.plugin.tools.push(tool);
        self
    }

    /// Look at each line of the shell before it runs. When this fails, the line does not run.
    #[must_use]
    pub fn tool_before<Fut, E>(
        mut self,
        run: impl Fn(ToolCall, HookContext) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = std::result::Result<Before, E>> + Send + 'static,
        E: Display,
    {
        self.plugin.before = Some(hook(run));
        self
    }

    /// Look at what a line printed before the model reads it. The model reads the text that
    /// this returns instead. When this fails, the model reads none of it.
    #[must_use]
    pub fn tool_after<Fut, E>(
        mut self,
        run: impl Fn(ToolResult, HookContext) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = std::result::Result<Option<String>, E>> + Send + 'static,
        E: Display,
    {
        self.plugin.after = Some(hook(run));
        self
    }

    /// Know of each request before it goes to the model. Text that this returns ends the turn
    /// before the request, as the reason.
    #[must_use]
    pub fn model_before<Fut, E>(
        mut self,
        run: impl Fn(ModelRequest, HookContext) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = std::result::Result<Option<String>, E>> + Send + 'static,
        E: Display,
    {
        self.plugin.model = Some(hook(run));
        self
    }

    #[must_use]
    pub fn command(mut self, command: SlashCommand) -> Self {
        self.plugin.commands.push(command);
        self
    }

    #[must_use]
    pub fn canvas(mut self, canvas: Canvas) -> Self {
        self.plugin.canvases.push(canvas);
        self
    }

    #[must_use]
    pub fn provider(mut self, provider: Provider) -> Self {
        self.plugin.providers.push(provider);
        self
    }

    #[must_use]
    pub fn sandbox(mut self, sandbox: Sandbox) -> Self {
        self.plugin.sandboxes.push(sandbox);
        self
    }

    pub(super) fn offered(self) -> (JoinSession, Plugin) {
        let plugin = self.plugin;
        let tools = plugin.tools.iter().map(|it| it.told.clone());
        let commands = plugin.commands.iter().map(|it| it.offered.clone());
        let canvases = plugin.canvases.iter().map(|it| it.offered.clone());
        let providers = plugin.providers.iter().map(|it| it.offered.clone());
        let sandboxes = plugin.sandboxes.iter().map(|it| it.offered.clone());
        let offered = filled!(JoinSession {
            about: self.about,
            prompt: self.prompt,
            tools: tools.collect(),
            hooks: plugin.hooks(),
            commands: commands.collect(),
            canvases: canvases.collect(),
            providers: providers.collect(),
            sandboxes: sandboxes.collect()
        });
        (offered, plugin)
    }
}

/// What the model reads of `value`.
fn printed(value: Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text,
        value => format!("{value:#}"),
    }
}

fn object(input: Value) -> Map<String, Value> {
    match input {
        Value::Object(input) => input,
        _ => Map::new(),
    }
}

fn find<'a, T>(all: &'a [T], is_it: impl Fn(&T) -> bool, what: &str) -> Answer<&'a T> {
    let found = all.iter().find(|it| is_it(it));
    found.ok_or_else(|| format!("the plugin has no {what}"))
}

impl Plugin {
    fn hooks(&self) -> Vec<DescribedHook> {
        let before = self.before.as_ref().map(|_| DescribedHook::ToolBefore);
        let after = self.after.as_ref().map(|_| DescribedHook::ToolAfter);
        let model = self.model.as_ref().map(|_| DescribedHook::ModelBefore);
        before.into_iter().chain(after).chain(model).collect()
    }

    pub(super) async fn run_tool(
        &self,
        asked: RunCommand,
        session: Session,
    ) -> Answer<CommandDone> {
        let name = &asked.command;
        let mut tool = find(&self.tools, |it| it.told.name == *name, name)?;
        if let Some(name) = &asked.subcommand {
            tool = find(&tool.below, |it| it.told.name == *name, name)?;
        }
        let Some(run) = tool.run.as_deref() else {
            return Ok(CommandDone::failed("it needs a subcommand"));
        };
        Ok(match run(asked.arguments, ToolContext { session }).await {
            Ok(value) => CommandDone::new(printed(value)),
            Err(why) => CommandDone::failed(why),
        })
    }

    pub(super) async fn run_hook(&self, asked: RunHook, session: Session) -> Answer<HookAnswer> {
        let subagent = asked.subagent;
        let context = HookContext { session, subagent };
        let missing = || "the plugin has no such hook".to_owned();
        Ok(match asked.at {
            HookAt::ToolBefore { line, about } => {
                let run = self.before.as_deref().ok_or_else(missing)?;
                match run(ToolCall { line, about }, context).await? {
                    Before::Run => HookAnswer::Continue,
                    Before::Change(text) => HookAnswer::Change { text },
                    Before::Refuse(reason) => HookAnswer::Refuse { reason },
                }
            }
            HookAt::ToolAfter {
                line,
                text,
                exit_code,
            } => {
                let run = self.after.as_deref().ok_or_else(missing)?;
                let result = ToolResult {
                    line,
                    text,
                    exit_code,
                };
                match run(result, context).await? {
                    Some(text) => HookAnswer::Change { text },
                    None => HookAnswer::Continue,
                }
            }
            HookAt::ModelBefore { model, messages } => {
                let run = self.model.as_deref().ok_or_else(missing)?;
                match run(ModelRequest { model, messages }, context).await? {
                    Some(reason) => HookAnswer::Refuse { reason },
                    None => HookAnswer::Continue,
                }
            }
            _ => return Err(missing()),
        })
    }

    pub(super) async fn run_command(
        &self,
        asked: RunSlashCommand,
        session: Session,
    ) -> Answer<Done> {
        let name = &asked.name;
        let command = find(&self.commands, |it| it.offered.name == *name, name)?;
        let call = asked.call;
        let context = CommandContext { session, call };
        let said = (command.run)(asked.args, context.clone()).await?;
        if let Value::String(text) = said {
            context.print(text).await.map_err(words)?;
        }
        Ok(Done::default())
    }

    pub(super) fn provider(&self, api: &str) -> Answer<&Provider> {
        find(&self.providers, |it| it.offered.api == api, api)
    }

    pub(super) fn sandbox(&self, mode: &str) -> Answer<&Sandbox> {
        find(&self.sandboxes, |it| it.offered.mode == mode, mode)
    }

    fn canvas(&self, name: &str) -> Answer<&Canvas> {
        find(&self.canvases, |it| it.offered.name == name, name)
    }

    pub(super) async fn open_canvas(
        &self,
        asked: StartCanvas,
        session: Session,
    ) -> Answer<CanvasResult> {
        let open = self.canvas(&asked.name)?.open.deref();
        let canvas = asked.name;
        open(object(asked.input), CanvasContext { session, canvas }).await
    }

    pub(super) async fn act_on_canvas(
        &self,
        asked: ActOnCanvas,
        session: Session,
    ) -> Answer<CanvasResult> {
        let canvas = self.canvas(&asked.name)?;
        let named = canvas.offered.actions.iter().zip(&canvas.actions);
        let mut named = named.filter(|(action, _)| action.name == asked.action);
        let (_, run) = named
            .next()
            .ok_or_else(|| format!("the canvas has no {}", asked.action))?;
        let canvas = asked.name;
        let result = run(object(asked.input), CanvasContext { session, canvas }).await?;
        Ok(filled!(CanvasResult { result }))
    }

    pub(super) async fn close_canvas(&self, asked: StopCanvas, session: Session) -> Answer<Done> {
        if let Some(close) = &self.canvas(&asked.name)?.close {
            let canvas = asked.name;
            close(CanvasContext { session, canvas }).await;
        }
        Ok(Done::default())
    }
}
