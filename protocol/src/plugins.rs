//! What Servo and a plugin that is a program of its own say to each other.
//!
//! Servo starts the program, and both send JSON-RPC 2.0 messages, one on each line, over its
//! standard input and output. The program says first what it adds, with [`JoinSession`]. Its
//! tools and hooks are asked with the messages that the program of an
//! [agent in code](crate::rpc::DescribedAgent) gets.

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::rpc::{DescribedHook, DescribedTool};
use crate::{ContextOp, PickItem, SessionId};

/// The version of this protocol, which the SDK that Servo puts beside a plugin always has.
pub const PROTOCOL: u32 = 1;

/// The variable that holds [`PROTOCOL`] for a program that Servo started as a plugin.
pub const PROTOCOL_ENV: &str = "SERVO_PLUGIN_PROTOCOL";

/// The variable that every process of one command has in a sandbox of a plugin.
pub const RUN_ENV: &str = "SERVO_RUN";

/// A request with its name on the wire and what it is answered with.
pub trait Ask: Serialize + DeserializeOwned + Send + 'static {
    const METHOD: &'static str;
    type Reply: Serialize + DeserializeOwned + Send + 'static;
}

macro_rules! asks {
    ($($side:literal { $($ask:ty => $method:literal -> $reply:ty,)+ })+) => {
        $($(impl Ask for $ask {
            const METHOD: &'static str = $method;
            type Reply = $reply;
        })+)+

        /// Every request with the JSON Schema of what it carries and which side sends it, for
        /// the committed contract snapshot.
        #[cfg(feature = "schema")]
        #[must_use]
        pub fn schemas() -> Value {
            let mut generator = schemars::SchemaGenerator::default();
            let mut methods = serde_json::Map::new();
            $($(methods.insert($method.to_owned(), serde_json::json!({
                "from": $side,
                "params": generator.subschema_for::<$ask>(),
                "reply": generator.subschema_for::<$reply>(),
            }));)+)+
            methods.insert(HAPPENED.to_owned(), serde_json::json!({
                "from": "servo",
                "params": generator.subschema_for::<Happened>(),
            }));
            serde_json::json!({
                "protocol": PROTOCOL,
                "methods": methods,
                "$defs": generator.take_definitions(true),
            })
        }
    };
}

asks! {
    "plugin" {
        JoinSession => "join" -> Joined,
        StartTurn => "session.send" -> Done,
        TellModel => "session.tell" -> Done,
        ReadContext => "session.context" -> ContextRead,
        EditContext => "session.context.edit" -> Done,
        Rename => "session.rename" -> Done,
        Log => "session.log" -> Done,
        SetStatus => "status.set" -> Done,
        AskOwner => "ui.ask" -> OwnerSaid,
        ShowText => "ui.print" -> Done,
        FillPrompt => "ui.fill" -> Done,
        Pick => "ui.pick" -> Picked,
        ShowPage => "ui.page" -> Done,
        AskModel => "models.ask" -> ModelSaid,
        RunLine => "shell.run" -> LineRan,
        StartAgent => "agents.start" -> AgentStarted,
        WaitForAgent => "agents.wait" -> AgentEnded,
        TellAgent => "agents.send" -> Done,
        StopAgent => "agents.stop" -> Done,
        ReadStore => "store.get" -> Stored,
        WriteStore => "store.set" -> Done,
        OpenCanvas => "canvas.open" -> Done,
        UpdateCanvas => "canvas.update" -> Done,
        CloseCanvas => "canvas.close" -> Done,
    }
    "servo" {
        crate::connection::RunCommand => "tool.run" -> crate::connection::CommandDone,
        crate::connection::RunHook => "hook.run" -> crate::connection::HookAnswer,
        RunSlashCommand => "command.run" -> Done,
        StartCanvas => "canvas.start" -> CanvasResult,
        ActOnCanvas => "canvas.act" -> CanvasResult,
        StopCanvas => "canvas.stop" -> Done,
        AskProvider => "provider.ask" -> ProviderSaid,
        ConnectProvider => "provider.connect" -> ProviderAt,
        ListProviderModels => "provider.models" -> ProviderModels,
        OpenSandbox => "sandbox.open" -> SandboxOpened,
        StopInSandbox => "sandbox.stop" -> Done,
        CloseSandbox => "sandbox.close" -> Done,
    }
}

/// The name of [`ProviderTold`] on the wire. It is not answered.
pub const PROVIDER_TOLD: &str = "provider.part";

/// The name of [`Happened`] on the wire. It is not answered.
pub const HAPPENED: &str = "event";

/// The name of [`CancelCommand`](crate::connection::CancelCommand) here.
pub const CANCEL: &str = "cancel";

macro_rules! message {
    ($($(#[$meta:meta])* $name:ident { $($(#[$field_meta:meta])* $field:ident: $ty:ty,)* })+) => {$(
        $(#[$meta])*
        #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[serde(default, deny_unknown_fields)]
        #[non_exhaustive]
        pub struct $name {
            $($(#[$field_meta])* pub $field: $ty,)*
        }
    )+};
}

message! {
    /// It was done.
    Done {}

    /// What a plugin adds. It is the first message of its program.
    JoinSession {
        protocol: u32,
        /// One line on what the plugin is for.
        about: String,
        /// Commands in the model's shell.
        tools: Vec<DescribedTool>,
        /// Where it wants to be asked.
        hooks: Vec<DescribedHook>,
        /// Slash commands of the owner.
        commands: Vec<OfferedCommand>,
        /// Pages beside the conversation.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        canvases: Vec<OfferedCanvas>,
        /// Services with models, which the owner names in their config.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        providers: Vec<OfferedProvider>,
        /// Places for commands to run in, which the owner chooses with `sandbox.mode`.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        sandboxes: Vec<OfferedSandbox>,
        /// What the model reads about it at the start of each session.
        #[serde(skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
    }

    /// What answers for the providers whose `api` in the config is this one.
    OfferedProvider {
        /// Lower-case letters, digits, hyphens, and underscores.
        api: String,
        /// The format of Servo's that it speaks, such as `chat_completions`. The plugin then
        /// only says where a request goes and with which headers. Without it, the plugin is
        /// given each request and sends it.
        #[serde(skip_serializing_if = "Option::is_none")]
        speaks: Option<String>,
        /// Whether it can say which models there are.
        lists: bool,
    }

    /// Where a provider is, from the owner's config or from the plugin.
    ProviderAt {
        #[serde(skip_serializing_if = "Option::is_none")]
        base_url: Option<String>,
        /// The key that the owner keeps for this provider.
        #[serde(skip_serializing_if = "Option::is_none")]
        api_key: Option<String>,
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        headers: BTreeMap<String, String>,
    }

    /// Have a model answer. Each piece of the answer is a [`ProviderTold`], and the reply is
    /// what is known at its end.
    AskProvider {
        call: u64,
        api: String,
        at: ProviderAt,
        request: ProviderRequest,
    }

    /// The conversation so far, as the model is to read it.
    ProviderRequest {
        model: String,
        system: String,
        messages: Vec<ProviderMessage>,
        tools: Vec<ProviderTool>,
        /// How much it is to think, such as `high`.
        #[serde(skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        max_output_tokens: Option<u64>,
        /// The JSON Schema of the answer, when it has to be JSON.
        #[serde(skip_serializing_if = "Option::is_none")]
        schema: Option<Value>,
        /// What else the owner set in the `extra_body` and `request` of the config.
        #[serde(skip_serializing_if = "Map::is_empty")]
        settings: Map<String, Value>,
    }

    ProviderMessage {
        /// `user`, `assistant`, or `tool` for the result of a call.
        role: String,
        parts: Vec<ProviderPart>,
        /// The `id` of the call that this is the result of.
        #[serde(skip_serializing_if = "Option::is_none")]
        call: Option<String>,
        /// Whether that call failed.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        failed: bool,
    }

    ProviderTool {
        name: String,
        about: String,
        /// The JSON Schema of its arguments.
        input: Value,
    }

    /// A piece of the answer to the [`AskProvider`] with the same `call`.
    ProviderTold {
        call: u64,
        part: Option<ProviderPart>,
    }

    /// The end of an answer.
    ProviderSaid {
        end: ProviderEnd,
        usage: ProviderUsage,
        #[serde(skip_serializing_if = "Option::is_none")]
        problem: Option<ProviderProblem>,
    }

    /// The tokens of one request.
    ProviderUsage {
        /// All of them, with those that were cached.
        input: u64,
        /// All of them, with those for thinking.
        output: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        cached: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_written: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        thinking: Option<u64>,
        /// In millionths of a US dollar, when the service says what it took.
        #[serde(skip_serializing_if = "Option::is_none")]
        cost_micros: Option<u64>,
    }

    /// Why there is no answer, or only a part of one.
    ProviderProblem {
        message: String,
        /// The HTTP status. Servo tries again after one that can pass, and without any, when
        /// the connection broke.
        #[serde(skip_serializing_if = "Option::is_none")]
        status: Option<u16>,
        #[serde(skip_serializing_if = "Option::is_none")]
        retry_after_s: Option<u64>,
        /// `context_length_exceeded` has Servo shorten the conversation.
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    }

    /// Say where the next request to a provider that [speaks](OfferedProvider::speaks) a format
    /// of Servo's goes. What the reply leaves out stays as it is in `at`, and its headers are
    /// added.
    ConnectProvider {
        call: u64,
        api: String,
        at: ProviderAt,
    }

    ListProviderModels {
        call: u64,
        api: String,
        at: ProviderAt,
    }

    ProviderModels { models: Vec<ProviderModel>, }

    ProviderModel {
        id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// In tokens.
        #[serde(skip_serializing_if = "Option::is_none")]
        context_window: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        max_output_tokens: Option<u64>,
        /// How much it can be asked to think. An empty list says that it cannot be.
        #[serde(skip_serializing_if = "Option::is_none")]
        efforts: Option<Vec<String>>,
        /// Whether it reads images.
        #[serde(skip_serializing_if = "Option::is_none")]
        images: Option<bool>,
    }

    /// Where commands run when the owner's `sandbox.mode` is this `mode`.
    OfferedSandbox {
        /// Lower-case letters, digits, hyphens, and underscores.
        mode: String,
        /// One line on where commands run, for the owner and the model.
        about: String,
    }

    /// Get a sandbox ready for the commands of a session or of an agent, before the first.
    OpenSandbox {
        call: u64,
        /// Its number, which [`StopInSandbox`] and [`CloseSandbox`] name.
        sandbox: u64,
        mode: String,
        at: SandboxAt,
    }

    /// What the commands in a sandbox work with. Every path is one on this computer, and the
    /// commands look for it at the same place.
    SandboxAt {
        /// The folder that commands start in.
        workspace: String,
        /// The folder for their temporary files.
        temp: String,
        /// Everything they need, the two above included. Each is a file or a folder.
        paths: Vec<SandboxPath>,
        /// What no command is to read, from `sandbox.read_deny`.
        closed: Vec<String>,
        /// `open`, `allowlist`, or `off`, from `sandbox.network`.
        network: String,
        /// The hosts that `allowlist` lets them reach.
        hosts: Vec<String>,
    }

    SandboxPath {
        path: String,
        /// Whether commands change it.
        writes: bool,
    }

    SandboxOpened {
        /// The program that brings a command into the sandbox, with its arguments. The command
        /// comes after them. `{cwd}` becomes the folder it runs in, and a `{env}` of its own
        /// becomes `--env` and a name for each of its variables. Without `{env}` the program is
        /// given the variables itself.
        command: Vec<String>,
        /// The variables that stay out, such as `HOME`. One that ends in `*` is the beginning
        /// of a name.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        without: Vec<String>,
        /// Variables for the program only, such as `DOCKER_HOST`.
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        variables: BTreeMap<String, String>,
        /// Whether it ends a command when it hears [`StopInSandbox`]. Without that, Servo ends
        /// only the program that brought the command there.
        stops: bool,
    }

    /// End a command, with everything it started. It can be over already.
    StopInSandbox {
        sandbox: u64,
        /// What the command has as [`RUN_ENV`].
        run: String,
        /// `INT`, `TERM`, or `KILL`.
        signal: String,
    }

    /// No command uses the sandbox any more.
    CloseSandbox { sandbox: u64, }

    /// A slash command of the owner.
    OfferedCommand {
        name: String,
        /// One line on what it does.
        about: String,
        /// The arguments that it takes, as `[branch]`.
        #[serde(skip_serializing_if = "Option::is_none")]
        usage: Option<String>,
    }

    /// A page beside the conversation, in an app that shows them.
    OfferedCanvas {
        /// Lower-case letters, digits, and hyphens.
        name: String,
        title: String,
        /// The icon of its tab, by its name in <https://lucide.dev/icons>.
        #[serde(skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
        /// One line on what it is for, for the owner and the model.
        about: String,
        /// A folder with an `index.html`, or an HTML file, in the folder of the plugin.
        page: String,
        /// The JSON Schema of what it can be opened with, which is an object.
        #[serde(skip_serializing_if = "Map::is_empty")]
        input: Map<String, Value>,
        actions: Vec<OfferedAction>,
    }

    /// Something that the page of a canvas and the model can have it do.
    OfferedAction {
        name: String,
        about: String,
        /// The JSON Schema of its input, which is an object.
        #[serde(skip_serializing_if = "Map::is_empty")]
        input: Map<String, Value>,
        /// Whether it changes nothing, so that the model's use of it is not asked about.
        reads: bool,
    }

    /// The session is open.
    Joined {
        session: JoinedSession,
        /// The version of Servo.
        servo: String,
    }

    /// The session that a plugin is in.
    JoinedSession {
        id: String,
        /// The folder it works in.
        cwd: String,
        /// Its model at the start, as `provider/model`.
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    }

    /// Have the session take a turn, once what it does now is done. The model reads the text as
    /// the plugin's, never as the owner's.
    StartTurn {
        text: String,
        /// What it is about, for the owner, as `a failed check`.
        cause: String,
    }

    /// Have the model read this with the next turn, or before the next request of one that runs.
    TellModel { text: String, }

    /// Read the conversation.
    ReadContext {}

    ContextRead {
        messages: Vec<ContextMessage>,
        /// The tokens of the last request.
        #[serde(skip_serializing_if = "Option::is_none")]
        tokens: Option<u64>,
        /// The most that the model takes.
        #[serde(skip_serializing_if = "Option::is_none")]
        limit: Option<u64>,
    }

    /// One message of the conversation.
    ContextMessage {
        id: String,
        /// `user`, `assistant`, or `outside` for text that came from somewhere else.
        role: String,
        text: String,
    }

    /// Change what the model reads of the conversation from its next request on. What the
    /// session keeps of it, and what the owner sees, stays as it is.
    EditContext {
        #[serde(skip_serializing_if = "Option::is_none")]
        op: Option<ContextOp>,
        /// The `id` of each message.
        messages: Vec<String>,
        /// What is read in place of them, for `summarize`.
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    }

    Rename { title: String, }

    /// Keep a line in the session that the owner reads.
    Log {
        message: String,
        /// How to go on, for something that went wrong. It is a warning then.
        #[serde(skip_serializing_if = "Option::is_none")]
        hint: Option<String>,
    }

    /// Show this while the session has nothing else to say, or nothing.
    SetStatus {
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    }

    /// Ask the owner, and wait for as long as they take.
    AskOwner {
        question: String,
        /// What there is to choose from. Without any, the owner writes the answer.
        choices: Vec<String>,
        /// Whether several can be chosen.
        multiple: bool,
    }

    OwnerSaid {
        /// Whether there is an answer. The owner can decline, and nobody may be there.
        answered: bool,
        /// What was chosen.
        choices: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    }

    /// Say something in answer to the slash command that runs, in Markdown.
    ShowText {
        call: u64,
        text: String,
    }

    /// Put text into the message field, for the owner to send.
    FillPrompt {
        call: u64,
        text: String,
    }

    /// Have the owner choose one of a list.
    Pick {
        call: u64,
        title: String,
        items: Vec<PickRow>,
    }

    PickRow {
        label: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    }

    Picked {
        /// Which one, counted from 0. Absent when the owner went back.
        #[serde(skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
    }

    /// Show a page of text until the owner closes it.
    ShowPage {
        call: u64,
        title: String,
        text: String,
    }

    /// Ask a model beside the conversation.
    AskModel {
        instructions: String,
        input: String,
        /// The JSON Schema of the answer.
        #[serde(skip_serializing_if = "Option::is_none")]
        schema: Option<Value>,
        /// As `provider/model`. Without it, it is the small model that Servo uses for its own work.
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        max_output_tokens: Option<u64>,
    }

    ModelSaid {
        text: String,
        /// Whether `text` is the whole answer.
        complete: bool,
        model: String,
        /// In millionths of a US dollar, when that is known.
        #[serde(skip_serializing_if = "Option::is_none")]
        cost_micros: Option<u64>,
    }

    /// Run a line for `bash` in the sandbox of the session, under the rules of the owner.
    RunLine {
        line: String,
        /// What it is for, which the owner reads when they are asked about it.
        about: String,
        /// How long it may take. Without it, two minutes.
        #[serde(skip_serializing_if = "Option::is_none")]
        timeout_s: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        input: Option<String>,
    }

    LineRan {
        /// Absent for one that was stopped.
        #[serde(skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        stdout: String,
        stderr: String,
        /// Whether it printed more than what is here.
        cut: bool,
        /// Why it was stopped, or why it did not run.
        #[serde(skip_serializing_if = "Option::is_none")]
        problem: Option<String>,
    }

    /// Start an agent, and go on while it works.
    StartAgent {
        task: String,
        /// What lists call it.
        #[serde(skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        instructions: Option<String>,
        read_only: bool,
    }

    AgentStarted { id: String, }
    WaitForAgent { id: String, }

    AgentEnded {
        state: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        answer: Option<String>,
    }

    TellAgent {
        id: String,
        text: String,
    }

    StopAgent { id: String, }

    /// Read what the plugin kept under `key`.
    ReadStore {
        scope: StoreScope,
        key: String,
    }

    Stored {
        #[serde(skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
    }

    /// Keep `value` under `key`, or drop what is there.
    WriteStore {
        scope: StoreScope,
        key: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
    }

    /// Open a canvas of the plugin with `input`.
    OpenCanvas {
        name: String,
        #[serde(skip_serializing_if = "Value::is_null")]
        input: Value,
    }

    /// Have the page of a canvas that is open show `data`.
    UpdateCanvas {
        name: String,
        data: Value,
    }

    CloseCanvas { name: String, }

    /// A canvas is opened. Its page shows the result.
    StartCanvas {
        name: String,
        input: Value,
    }

    /// The page of a canvas, or the model, runs an action of it.
    ActOnCanvas {
        name: String,
        action: String,
        input: Value,
    }

    /// The canvas with this name was closed, so a server that it has is not needed.
    StopCanvas { name: String, }

    CanvasResult {
        #[serde(skip_serializing_if = "Value::is_null")]
        result: Value,
        /// Where the plugin's own server has the page, on this computer. Only for a canvas that
        /// is opened and has no page in the plugin's folder.
        #[serde(skip_serializing_if = "Option::is_none")]
        address: Option<String>,
        /// What a canvas that is opened is called from now on.
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    }

    /// The owner ran a slash command.
    RunSlashCommand {
        /// What the requests of `ui` that answer it name it by.
        call: u64,
        name: String,
        /// What was typed after the name.
        args: String,
    }
}

/// What the `servo` of a plugin's `package.json` says it adds, which the owner approves before
/// any of it runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct Adds {
    /// The commands in the model's shell, by their names.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    /// The slash commands, by their names.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<String>,
    /// The canvases, by their titles.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub canvases: Vec<String>,
    /// The providers, by their `api`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<String>,
    /// The sandboxes, by their `mode`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sandboxes: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hooks: Vec<DescribedHook>,
    /// What the model reads about it at the start of each session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

/// What a plugin asks of sessions that costs money or shows it what the owner works on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Uses {
    /// Start turns, tell the model something, and ask a model.
    Turns,
    /// Read the conversation, and hear each message.
    Conversation,
    /// Start agents.
    Agents,
    /// Run lines in the sandbox.
    Shell,
    /// Change what the model reads of the conversation.
    Context,
    /// Have Servo's own commands, such as `memory` and `agent`, in those lines.
    Servo,
}

impl Uses {
    /// As `package.json` writes it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Turns => "turns",
            Self::Conversation => "conversation",
            Self::Agents => "agents",
            Self::Shell => "shell",
            Self::Context => "context",
            Self::Servo => "servo",
        }
    }

    /// What the request `method` of a plugin needs. `None` for what every plugin may ask.
    #[must_use]
    pub fn of(method: &str) -> Option<Self> {
        match method {
            StartTurn::METHOD | TellModel::METHOD | AskModel::METHOD => Some(Self::Turns),
            ReadContext::METHOD => Some(Self::Conversation),
            StartAgent::METHOD | WaitForAgent::METHOD | TellAgent::METHOD | StopAgent::METHOD => {
                Some(Self::Agents)
            }
            RunLine::METHOD => Some(Self::Shell),
            EditContext::METHOD => Some(Self::Context),
            _ => None,
        }
    }
}

impl JoinSession {
    /// What of it the owner approves.
    #[must_use]
    pub fn adds(&self) -> Adds {
        let prompt = self.prompt.as_deref().map(str::trim);
        Adds {
            tools: self.tools.iter().map(|it| it.name.clone()).collect(),
            commands: self.commands.iter().map(|it| it.name.clone()).collect(),
            canvases: self.canvases.iter().map(OfferedCanvas::shown).collect(),
            providers: self.providers.iter().map(|it| it.api.clone()).collect(),
            sandboxes: self.sandboxes.iter().map(|it| it.mode.clone()).collect(),
            hooks: self.hooks.clone(),
            prompt: prompt.filter(|it| !it.is_empty()).map(str::to_owned),
        }
    }
}

impl OfferedCanvas {
    /// What the owner knows it by.
    fn shown(&self) -> String {
        match self.title.trim() {
            "" => self.name.clone(),
            title => title.to_owned(),
        }
    }
}

impl Adds {
    /// What is in here and not in `approved`, in words, or `None` when nothing is.
    #[must_use]
    pub fn beyond(&self, approved: &Self) -> Option<String> {
        let names = |what: &str, these: &[String], those: &[String]| {
            let new = these.iter().find(|name| !those.contains(name));
            new.map(|name| format!("{what} {name}"))
        };
        names("the command", &self.tools, &approved.tools)
            .or_else(|| names("the slash command", &self.commands, &approved.commands))
            .or_else(|| names("the canvas", &self.canvases, &approved.canvases))
            .or_else(|| names("the provider", &self.providers, &approved.providers))
            .or_else(|| names("the sandbox", &self.sandboxes, &approved.sandboxes))
            .or_else(|| {
                let new = self.hooks.iter().find(|it| !approved.hooks.contains(it));
                new.map(|hook| {
                    let name = serde_json::to_value(hook).unwrap_or_default();
                    format!("the hook {}", name.as_str().unwrap_or_default())
                })
            })
            .or_else(|| {
                let trimmed = |adds: &Self| adds.prompt.as_deref().map(|it| it.trim().to_owned());
                let is_new = self.prompt.is_some() && trimmed(self) != trimmed(approved);
                is_new.then(|| "another text in the prompt".to_owned())
            })
    }
}

impl ProviderProblem {
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            message,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }
}

/// So that `?` makes one of any error, which Servo takes for a broken connection.
impl<E: std::error::Error> From<E> for ProviderProblem {
    fn from(error: E) -> Self {
        Self::new(error.to_string())
    }
}

impl ProviderModel {
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            id,
            ..Self::default()
        }
    }
}

impl SandboxOpened {
    /// One that `command` brings each command into.
    #[must_use]
    pub fn new<T: Into<String>>(command: impl IntoIterator<Item = T>) -> Self {
        Self {
            command: command.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }

    with_fields!(
        with_without => without: Vec<String>,
        with_variables => variables: BTreeMap<String, String>,
    );
}

/// A piece of a message, as a model wrote it or is to read it.
///
/// `keep` is for whatever the service needs to get back with a piece, such as a signature.
/// Servo keeps it, and hands it over with the piece in each later request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ProviderPart {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep: Option<Value>,
    },
    Thinking {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep: Option<Value>,
    },
    /// One whole call of a tool.
    Call {
        id: String,
        name: String,
        /// The JSON that the model wrote, as text.
        arguments: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep: Option<Value>,
    },
    /// An image, a document, or a recording, which only a request has.
    File {
        media_type: String,
        name: String,
        /// In base64.
        data: String,
    },
}

/// How the answer of a model ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ProviderEnd {
    /// It said all it wanted, or waits for the results of its calls.
    #[default]
    Done,
    /// It reached the most tokens that it may write.
    Length,
    /// The service or the model refused.
    Refused,
}

/// Who shares what a plugin keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum StoreScope {
    #[default]
    Session,
    /// The sessions in the same project.
    Project,
    /// All sessions of the owner.
    User,
}

/// Something that happened in the session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "event")]
#[non_exhaustive]
pub enum Happened {
    #[serde(rename = "turn.started")]
    TurnStarted {},
    #[serde(rename = "turn.ended")]
    TurnEnded {
        /// `completed`, or why it did not get to its end.
        reason: String,
    },
    /// The owner or somebody else sent a message.
    #[serde(rename = "message")]
    Message { text: String },
    #[serde(rename = "session.ended")]
    SessionEnded {},
}

impl AskModel {
    /// Ask the small model about `input`.
    #[must_use]
    pub fn new(input: impl Into<String>) -> Self {
        Self {
            input: input.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_instructions => instructions: String,
        with_schema => schema: Option<Value>,
        with_model => model: Option<String>,
        with_max_output_tokens => max_output_tokens: Option<u64>,
    );
}

impl EditContext {
    /// Do `op` with the messages that have the ids `messages`.
    #[must_use]
    pub fn new(op: ContextOp, messages: Vec<String>) -> Self {
        Self {
            op: Some(op),
            messages,
            ..Self::default()
        }
    }

    with_fields!(with_text => text: Option<String>);
}

impl RunLine {
    /// Run `line`, which is for what `about` says.
    #[must_use]
    pub fn new(line: impl Into<String>, about: impl Into<String>) -> Self {
        Self {
            line: line.into(),
            about: about.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_timeout_s => timeout_s: Option<u64>,
        with_input => input: Option<String>,
    );
}

impl StartAgent {
    #[must_use]
    pub fn new(task: impl Into<String>) -> Self {
        Self {
            task: task.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_label => label: Option<String>,
        with_model => model: Option<String>,
        with_instructions => instructions: Option<String>,
        with_read_only => read_only: bool,
    );
}

impl PickRow {
    #[must_use]
    pub fn new(label: impl Into<String>, detail: Option<String>) -> Self {
        Self {
            label: label.into(),
            detail,
        }
    }
}

impl JoinedSession {
    #[must_use]
    pub fn new(id: &SessionId, cwd: impl Into<String>, model: Option<String>) -> Self {
        Self {
            id: id.to_string(),
            cwd: cwd.into(),
            model,
        }
    }
}

impl From<PickRow> for PickItem {
    fn from(row: PickRow) -> Self {
        let mut item = Self::new(row.label);
        item.detail = row.detail;
        item
    }
}
