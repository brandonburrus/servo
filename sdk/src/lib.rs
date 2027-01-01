//! Agents of your own, built in code.
//!
//! An [`Agent`] is a part of your program: it has your instructions and your [`Tool`]s, and
//! Servo's loop, providers, and sandbox. The loop runs in a `servo` program that this starts,
//! and your tools run here.
//!
//! ```no_run
//! use schemars::JsonSchema;
//! use serde::Deserialize;
//! use servo_agent_sdk::{Agent, Tool};
//!
//! #[derive(Deserialize, JsonSchema)]
//! struct FindOrder {
//!     /// The number of the order, such as `A-1001`.
//!     id: String,
//! }
//!
//! # async fn example() -> servo_agent_sdk::Result<()> {
//! let agent = Agent::new("support")
//!     .model("anthropic/claude-sonnet-5-6")
//!     .instructions("You help the customers of a bike shop with their orders.")
//!     .tool(Tool::new(
//!         "find-order",
//!         "Find one order by its number.",
//!         |args: FindOrder| async move { Ok::<_, String>(format!("{} is on its way", args.id)) },
//!     ));
//!
//! let result = agent.run("Where is order A-1001?").await?;
//! println!("{}", result.output);
//! # Ok(())
//! # }
//! ```
//!
//! [`stream`](Agent::stream) says what happens until the result is there, and
//! [`run_as`](Agent::run_as) has an answer in the shape of a type. A [`session`](Agent::session)
//! is a conversation of more than one message.
//!
//! The tools are commands in a real shell, so the model can pipe one into another. Servo's sandbox
//! holds that shell: with nothing else set it has an empty folder, no other file of anybody's, and
//! no network. A [`Shell`] opens as much as you name.
//!
//! All of this needs a Tokio runtime with its time and I/O drivers on.

use std::path::PathBuf;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio::sync::Mutex;

mod below;
mod built_in;
mod error;
mod home;
mod hooks;
mod options;
mod program;
mod result;
mod session;
mod shell;
mod start;
mod tool;

pub use built_in::{AnyTool, ContextFiles, Jobs, Mcp, Memory, SearchService, Web};
pub use error::{Error, Result};
pub use hooks::{Before, Hooks, ModelBefore, RunEnd, ToolAfter, ToolBefore};
pub use options::{Decision, Limits, Permission, Question, Reply};
pub use result::{RunResult, Usage};
pub use session::{Event, RunStream, Session};
pub use shell::Shell;
pub use start::Start;
pub use tool::{Call, Handler, Tool, WithArgs, WithCall};

use self::built_in::{Either, Part};
use self::home::Home;
use self::options::Handlers;
use self::program::Program;
use self::session::With;
use self::tool::Context;
use servo_agent_protocol::rpc::{
    DescribedAgent, Need, OpenSession, Opening, SecretKey, StartSession, Which,
};
pub use servo_agent_protocol::{AnswerError, ErrorCode, PermissionMode, SessionId};

/// The command that opens the skills of an agent.
const SKILL: &str = "skill";
/// The command that asks whoever the agent talks to.
const ASK_USER: &str = "ask-user";

/// Where the key of the provider comes from.
#[derive(Clone, Debug)]
enum Key {
    /// The variable that is named after the provider.
    Usual,
    Variable(String),
    Given(SecretKey),
}

/// What both kinds of agent are made of.
#[derive(Clone, Debug)]
struct Parts {
    name: String,
    about: String,
    /// Empty when nothing is said of it.
    model: String,
    instructions: String,
    tools: Vec<Tool>,
    built_in: Vec<Part>,
    agents: Vec<Parts>,
    hooks: Hooks,
    skills: Vec<PathBuf>,
    settings: Map<String, Value>,
    shell: Option<Shell>,
    key: Key,
    limits: Option<Limits>,
    handlers: Handlers,
    home: Option<PathBuf>,
    program: Option<PathBuf>,
    /// The `servo` that its sessions run in, once there is one.
    running: Arc<Mutex<Option<Arc<Program>>>>,
}

macro_rules! agent {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Debug)]
        pub struct $name(Parts);

        impl $name {
            /// An agent that you call `name`, with lower-case letters, digits, and hyphens. An
            /// agent that [has it](Self::agent) starts it by that.
            #[must_use]
            pub fn new(name: impl Into<String>) -> Self {
                Self(Parts::new(name.into()))
            }

            /// The model it runs on, which is written `provider/model`. Each agent needs one, but
            /// for one that another [has](Self::agent): it runs on the model of that one when
            /// nothing is said here.
            #[must_use]
            pub fn model(mut self, model: impl Into<String>) -> Self {
                self.0.model = model.into();
                self
            }

            /// What the model reads first: what it is, whom it talks to, and what it is for.
            #[must_use]
            pub fn instructions(mut self, text: impl Into<String>) -> Self {
                self.0.instructions = text.into();
                self
            }

            /// Add a [`Tool`] of your own, or one of Servo: [`Web`], [`Memory`], [`Jobs`],
            /// [`Mcp`], or [`ContextFiles`].
            #[must_use]
            pub fn tool(mut self, tool: impl Into<AnyTool>) -> Self {
                match tool.into().0 {
                    Either::Own(tool) => self.0.tools.push(tool),
                    Either::BuiltIn(part) => self.0.built_in.push(part),
                }
                self
            }

            /// Add several, as [`tool`](Self::tool) adds one.
            #[must_use]
            pub fn tools<T: Into<AnyTool>>(self, tools: impl IntoIterator<Item = T>) -> Self {
                tools.into_iter().fold(self, |agent, tool| agent.tool(tool))
            }

            /// Add an agent that the model can start, with its `agent` command. It works on one
            /// task in a conversation of its own, and its answer comes back to this one.
            ///
            /// The model chooses by what the agent is [for](Agent::about), so it needs that, and
            /// [`instructions`](Self::instructions). It has its own tools and no others: give it
            /// a clone of a tool that both are to have. This agent does not get what only that
            /// one has.
            ///
            /// It works in the session and the shell of this one, so a [`shell`](Self::shell) of
            /// its own can only be the same one without writing. The [`limits`](Self::limits) of
            /// this one hold for both together, and its own, when it has some, for each task.
            /// Handlers, [`hooks`](Self::hooks), keys, settings, and further agents belong to
            /// this one. No session is opened when the other has such a thing of its own.
            #[must_use]
            pub fn agent(mut self, agent: Agent) -> Self {
                self.0.agents.push(agent.0);
                self
            }

            /// Add several, as [`agent`](Self::agent) adds one.
            #[must_use]
            pub fn agents(self, agents: impl IntoIterator<Item = Agent>) -> Self {
                agents.into_iter().fold(self, Self::agent)
            }

            /// Run functions of yours at fixed points of each run.
            #[must_use]
            pub fn hooks(mut self, hooks: Hooks) -> Self {
                self.0.hooks = hooks;
                self
            }

            /// The shell that the model has. Without this it is [`Shell::scratch`].
            #[must_use]
            pub fn shell(mut self, shell: Shell) -> Self {
                self.0.shell = Some(shell);
                self.0.running = Arc::default();
                self
            }

            /// Which lines of the shell run at once. Without this it is
            /// [`PermissionMode::All`] in a sandboxed [`Shell::scratch`], where there is nothing
            /// to protect, and [`PermissionMode::Manual`] in any other. That one asks
            /// [`on_permission`](Self::on_permission) about each program that does more than
            /// read.
            ///
            /// The agent's own commands run in every mode, also in a pipe or a script, but for a
            /// [`Tool`] that [asks](Tool::ask).
            #[must_use]
            pub fn permissions(self, mode: PermissionMode) -> Self {
                self.setting("permissions.mode", mode.as_str())
            }

            /// What each run may use. Without this it is [`Limits::default`].
            #[must_use]
            pub fn limits(mut self, limits: Limits) -> Self {
                self.0.limits = Some(limits);
                self
            }

            /// Decide what the model may run when that is not decided yet, such as a
            /// [`Tool`] that [asks](Tool::ask). Without a handler it is refused.
            ///
            /// It can take as long as a person needs. It is dropped once its answer does not
            /// count any more, as when the run is interrupted.
            #[must_use]
            pub fn on_permission<Fut>(
                mut self,
                handler: impl Fn(Permission) -> Fut + Send + Sync + 'static,
            ) -> Self
            where
                Fut: Future<Output = Decision> + Send + 'static,
            {
                let handler = move |asked| Box::pin(handler(asked)) as _;
                self.0.handlers.permission = Some(Arc::new(handler));
                self
            }

            /// The key of the provider.
            ///
            /// It goes to Servo over the connection, and is in no file and in the environment of
            /// no command.
            #[must_use]
            pub fn api_key(mut self, key: impl Into<String>) -> Self {
                self.0.key = Key::Given(SecretKey::new(key));
                self
            }

            /// The variable that has the key of the provider. Without this it is the first of
            /// [`key_variables`] that is set, such as `ANTHROPIC_API_KEY`.
            #[must_use]
            pub fn api_key_env(mut self, name: impl Into<String>) -> Self {
                self.0.key = Key::Variable(name.into());
                self
            }

            /// Keep the sessions in the folder `path`, so that [`resume`](Self::resume) can go on
            /// with one later. Without this each is deleted once it ends, and the rest, such as
            /// what [`Memory`] holds, goes with the agent.
            ///
            /// Name it once, and clone the agent for what differs from user to user: each call
            /// of this starts another `servo`.
            ///
            /// One program at a time uses a folder. Your own `~/.servo` is not one for an agent.
            #[must_use]
            pub fn home(mut self, path: impl Into<PathBuf>) -> Self {
                self.0.home = Some(path.into());
                self.0.running = Arc::default();
                self
            }

            /// The `servo` program to start. Without this it is the one on the `PATH`.
            #[must_use]
            pub fn servo(mut self, program: impl Into<PathBuf>) -> Self {
                self.0.program = Some(program.into());
                self.0.running = Arc::default();
                self
            }

            /// A setting of Servo's config by its key, such as `providers.local.base_url`. The
            /// files of an installed Servo are not read, so this is all the config there is.
            #[must_use]
            pub fn setting(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
                self.0.settings.insert(key.into(), value.into());
                self
            }

            /// Say `text`, and wait for the result. The model does not know of any other run: a
            /// [`session`](Self::session) is for more than one message.
            ///
            /// This begins once it is awaited, and a [context](Start::context) can be given
            /// before that. It fails when the agent cannot be built, when there is no `servo` to
            /// run it, and when there is no answer, with why.
            pub fn run(&self, text: impl Into<String>) -> Start<RunResult> {
                let text = text.into();
                Start::new(&self.0, |session| async move { session.run(text).await })
            }

            /// The same for an answer that has the shape of `T`, as
            /// [`Session::run_as`] has it.
            pub fn run_as<T>(&self, text: impl Into<String>) -> Start<RunResult<T>>
            where
                T: DeserializeOwned + JsonSchema + Send + 'static,
            {
                let text = text.into();
                Start::new(&self.0, |session| async move { session.run_as(text).await })
            }

            /// The same, with what happens until the result is there.
            pub fn stream(&self, text: impl Into<String>) -> Start<RunStream> {
                let text = text.into();
                Start::new(&self.0, |session| async move { session.stream(text).await })
            }

            /// Begin a conversation. It fails when the agent cannot be built, or there is no
            /// `servo` to run it.
            pub fn session(&self) -> Start<Session> {
                Start::new(&self.0, |session| async move { Ok(session) })
            }

            /// Go on with the session `id`, which is in the [`home`](Self::home) of this agent.
            /// It fails as [`session`](Self::session) does, and when there is no such session.
            pub fn resume(&self, id: &SessionId) -> Start<Session> {
                self.session().with_id(id)
            }
        }
    };
}

agent! {
    /// An agent with what most need: your tools, the skills you name, and a way to ask whoever it
    /// talks to.
    ///
    /// Each clone runs its sessions in the same `servo`.
    Agent
}

agent! {
    /// An agent that has only what you give it. [`Agent`] is the same with a few commands of
    /// Servo.
    ///
    /// Without any tool the model has the programs of the system and nothing of yours.
    AgentLoop
}

impl Agent {
    /// What it is for, in a sentence. The model of an agent that [has it](Self::agent) reads this
    /// to choose.
    #[must_use]
    pub fn about(mut self, text: impl Into<String>) -> Self {
        self.0.about = text.into();
        self
    }

    /// Add the skills in `folder`, which has a folder for each with a `SKILL.md`.
    #[must_use]
    pub fn skills(mut self, folder: impl Into<PathBuf>) -> Self {
        self.0.skills.push(folder.into());
        self
    }

    /// Let the model ask whoever it talks to, with its `ask-user` command, and have `handler`
    /// get the answer. It gets questions that are asked together one after the other, and the run
    /// always waits for them. The handler is dropped once the question is over, as when the run is
    /// interrupted.
    #[must_use]
    pub fn on_question<Fut>(
        mut self,
        handler: impl Fn(Question) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = Reply> + Send + 'static,
    {
        let handler = move |asked| Box::pin(handler(asked)) as _;
        self.0.handlers.question = Some(Arc::new(handler));
        self
    }
}

impl Parts {
    fn new(name: String) -> Self {
        Self {
            name,
            about: String::new(),
            model: String::new(),
            instructions: String::new(),
            tools: Vec::new(),
            built_in: Vec::new(),
            agents: Vec::new(),
            hooks: Hooks::default(),
            skills: Vec::new(),
            settings: Map::new(),
            shell: None,
            key: Key::Usual,
            limits: None,
            handlers: Handlers::default(),
            home: None,
            program: None,
            running: Arc::default(),
        }
    }

    fn shell(&self) -> Shell {
        self.shell.clone().unwrap_or_else(Shell::scratch)
    }

    /// The tool `name` of the first agent below that has it.
    fn tool_below(&self, name: &str) -> Option<&Tool> {
        let mut tools = self.agents.iter().flat_map(|agent| &agent.tools);
        tools.find(|tool| tool.told().name == name)
    }

    /// Every tool that a session can ask for.
    fn all_tools(&self) -> Arc<[Tool]> {
        let below = self.agents.iter().flat_map(|agent| &agent.tools);
        self.tools.iter().chain(below).cloned().collect()
    }

    /// What Servo is told of it.
    fn described(&self) -> Result<DescribedAgent> {
        if self.model.is_empty() {
            return Err(Error::Invalid(format!(
                "the agent {} has no model",
                self.name
            )));
        }
        let mut commands = Vec::new();
        if !self.skills.is_empty() {
            commands.push(SKILL.to_owned());
        }
        if self.handlers.question.is_some() {
            commands.push(ASK_USER.to_owned());
        }
        let skills = self.skills.iter().map(std::path::absolute);
        let skills = skills
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(|error| Error::Invalid(error.to_string()))?;
        let mut agent = DescribedAgent::new(&self.model, &self.instructions)
            .with_tools(self.tools.iter().map(|tool| tool.told().clone()).collect())
            .with_commands(commands)
            .with_skills(skills)
            .with_settings(self.settings.clone())
            .with_shell(self.shell().described()?)
            .with_hooks(self.hooks.described())
            .with_key(self.key()?);
        for part in &self.built_in {
            part.describe(&mut agent);
        }
        for one in &self.agents {
            below::describe(one, self, &mut agent)?;
        }
        Ok(agent)
    }

    /// The key of the provider. Servo says so when it needs one and has none.
    fn key(&self) -> Result<Option<SecretKey>> {
        match &self.key {
            Key::Given(key) => Ok(Some(key.clone())),
            Key::Variable(name) => match std::env::var(name) {
                Ok(key) if !key.is_empty() => Ok(Some(SecretKey::new(key))),
                _ => Err(Error::Invalid(format!(
                    "the variable {name} has no key in it"
                ))),
            },
            Key::Usual => {
                let provider = self.model.split('/').next().unwrap_or_default();
                let mut keys = key_variables(provider).into_iter();
                let key =
                    keys.find_map(|name| std::env::var(name).ok().filter(|key| !key.is_empty()));
                Ok(key.map(SecretKey::new))
            }
        }
    }

    /// The `servo` that runs, or a new one.
    async fn program(&self) -> Result<Arc<Program>> {
        let mut running = self.running.lock().await;
        if let Some(program) = running.as_ref().filter(|program| program.is_there()) {
            return Ok(Arc::clone(program));
        }
        let home = self
            .home
            .as_deref()
            .map_or_else(Home::temporary, Home::kept);
        let home = home.map_err(|error| {
            Error::NoServo(format!("the folder for its files cannot be made: {error}"))
        })?;
        let program = self.program.as_deref();
        // Without a sandbox its commands are those of whoever runs this.
        let user_home = self.shell().unsandboxed.then(shell::user_home).flatten();
        let program = Program::start(program, Arc::new(home), user_home).await?;
        *running = Some(Arc::clone(&program));
        Ok(program)
    }

    async fn open(&self, id: Option<&SessionId>, context: Option<Context>) -> Result<Session> {
        let described = self.described()?;
        let workspace = described.shell.workspace.clone();
        let which = match (id, workspace) {
            (Some(id), _) => Which::Id(id.clone()),
            (None, Some(workspace)) => Which::New(StartSession::new(workspace)),
            (None, None) => Which::New(StartSession::chat()),
        };
        let program = self.program().await?;
        let with = With {
            limits: self.limits.unwrap_or_default(),
            tools: self.all_tools(),
            handlers: self.handlers.clone(),
            hooks: self.hooks.clone(),
            is_resumed: id.is_some(),
            context,
        };
        // In a task, so that a session is closed that opens after nobody waits for it any more.
        let opening = tokio::spawn(begin(program, which, described, with));
        opening
            .await
            .unwrap_or_else(|error| Err(Error::Gone(error.to_string())))
    }
}

/// Open the session `which` in `program`.
async fn begin(
    program: Arc<Program>,
    which: Which,
    described: DescribedAgent,
    with: With,
) -> Result<Session> {
    let open = OpenSession::new(which).with_agent(Some(described));
    let opened = match program.call(&open).await? {
        Opening::Opened(opened) => opened,
        Opening::Needs(need) => return Err(needs(&need)),
        _ => {
            return Err(Error::Gone(
                "servo gave an answer that is not known".to_owned(),
            ));
        }
    };
    Session::begin(program, opened.handle, opened.id, with).await
}

/// The variables that the key of `provider` is looked for in, the first one first.
#[must_use]
pub fn key_variables(provider: &str) -> Vec<String> {
    let names: &[&str] = match provider {
        "google" => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        "opencode-go" => &["OPENCODE_API_KEY"],
        "vercel" => &["AI_GATEWAY_API_KEY"],
        "zai" | "zai-coding" => &["ZHIPU_API_KEY"],
        _ => {
            return vec![format!(
                "{}_API_KEY",
                provider.to_uppercase().replace('-', "_")
            )];
        }
    };
    names.iter().map(|name| (*name).to_owned()).collect()
}

/// Why nothing was opened, where an app would ask its owner.
fn needs(need: &Need) -> Error {
    let (problem, hint) = match need {
        Need::Provider => (
            "the provider of the model is not set up",
            "give the agent a key with api_key, and a provider that Servo does not know its \
             providers.<name>.base_url with setting",
        ),
        Need::Locked(_) | Need::StopOld(_) => (
            "the session is open in another program",
            "close it there first",
        ),
        _ => (
            "the session needs something that a program cannot give it",
            "",
        ),
    };
    Error::Refused {
        code: ErrorCode::NotAvailable,
        problem: problem.to_owned(),
        hint: hint.to_owned(),
    }
}

#[cfg(test)]
mod scripted;
#[cfg(test)]
mod tests;
