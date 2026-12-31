//! Agents of your own, built in code.
//!
//! An [`Agent`] is a part of your program: it has your instructions and your [`Tool`]s, and
//! Servo's loop, providers, and sandbox. The loop runs in a `servo` program that this starts,
//! and your tools run here.
//!
//! ```no_run
//! use schemars::JsonSchema;
//! use serde::Deserialize;
//! use servo_agent_sdk::agent::{Agent, Tool};
//!
//! #[derive(Deserialize, JsonSchema)]
//! struct FindOrder {
//!     /// The number of the order, such as `A-1001`.
//!     id: String,
//! }
//!
//! # async fn example() -> servo_agent_sdk::agent::Result<()> {
//! let agent = Agent::new("anthropic/claude-sonnet-5-6")
//!     .instructions("You help the customers of a bike shop with their orders.")
//!     .tool(Tool::new(
//!         "find-order",
//!         "Find one order by its number.",
//!         |args: FindOrder| async move { Ok::<_, String>(format!("{} is on its way", args.id)) },
//!     ));
//!
//! let session = agent.session().await?;
//! let answer = session.ask("Where is order A-1001?").await?;
//! println!("{answer}");
//! # Ok(())
//! # }
//! ```
//!
//! The tools are commands in a real shell, so the model can pipe one into another. Servo's sandbox
//! holds that shell: with nothing else set it has an empty folder, no other file of anybody's, and
//! no network. A [`Shell`] opens as much as you name.
//!
//! All of this needs a Tokio runtime with its time and I/O drivers on.

use std::any::Any;
use std::path::PathBuf;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio::sync::Mutex;

mod built_in;
mod error;
mod home;
mod options;
mod program;
mod session;
mod shell;
mod tool;

pub use built_in::{
    BuiltIn, ContextFiles, Jobs, Mcp, Memory, Part, SearchService, Subagent, Subagents, Web,
};
pub use error::{Error, Result};
pub use options::{Decision, Limits, Permission, Question, Reply};
pub use session::{Answer, Event, Run, Session};
pub use shell::Shell;
pub use tool::{Call, Handler, Tool, WithArgs, WithCall};

use self::home::Home;
use self::options::Handlers;
use self::program::Program;
use self::session::With;
use self::tool::Context;
use crate::ErrorCode;
pub use crate::protocol::PermissionMode;
use crate::protocol::SessionId;
use crate::protocol::rpc::{
    DescribedAgent, Need, OpenSession, Opening, SecretKey, StartSession, Which,
};

/// The command that opens the skills of an agent.
const SKILL: &str = "skill";
/// The command that asks whoever the agent talks to.
const ASK_USER: &str = "ask-user";
/// The command that reads files where there is no shell to do it.
const READ: &str = "read";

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
    model: String,
    instructions: String,
    tools: Vec<Tool>,
    built_in: Vec<Part>,
    skills: Vec<PathBuf>,
    settings: Map<String, Value>,
    shell: Option<Shell>,
    key: Key,
    limits: Limits,
    handlers: Handlers,
    home: Option<PathBuf>,
    program: Option<PathBuf>,
    /// Whether it has the commands of Servo that most agents need.
    is_loop: bool,
    /// The `servo` that its sessions run in, once there is one.
    running: Arc<Mutex<Option<Arc<Program>>>>,
}

macro_rules! agent {
    ($(#[$meta:meta])* $name:ident, is_loop: $is_loop:literal) => {
        $(#[$meta])*
        #[derive(Clone, Debug)]
        pub struct $name(Parts);

        impl $name {
            /// An agent on `model`, which is written `provider/model`.
            #[must_use]
            pub fn new(model: impl Into<String>) -> Self {
                Self(Parts::new(model.into(), $is_loop))
            }

            /// What the model reads first: what it is, whom it talks to, and what it is for.
            #[must_use]
            pub fn instructions(mut self, text: impl Into<String>) -> Self {
                self.0.instructions = text.into();
                self
            }

            /// Add a command of your own.
            #[must_use]
            pub fn tool(mut self, tool: Tool) -> Self {
                self.0.tools.push(tool);
                self
            }

            /// Add a part of Servo: [`Memory`], [`Subagents`], [`Jobs`], [`Web`], [`Mcp`], or
            /// [`ContextFiles`].
            #[must_use]
            pub fn with(mut self, part: impl BuiltIn) -> Self {
                self.0.built_in.push(part.into());
                self
            }

            /// The shell that the model has. Without this it is [`Shell::scratch`].
            #[must_use]
            pub fn shell(mut self, shell: Shell) -> Self {
                self.0.shell = Some(shell);
                self.0.running = Arc::default();
                self
            }

            /// Give the model no shell. `bash` then runs one of the commands of the agent at a
            /// time and nothing else, so there is no pipe and no file.
            ///
            /// It needs no sandbox, so it also runs where that cannot, such as in most
            /// containers.
            #[must_use]
            pub fn without_shell(mut self) -> Self {
                self.0.shell = None;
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
                self.0.limits = limits;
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

            /// Begin a conversation.
            ///
            /// # Errors
            ///
            /// When the agent cannot be built, or there is no `servo` to run it.
            pub async fn session(&self) -> Result<Session> {
                self.0.open(None, None).await
            }

            /// Begin a conversation with `context`, which the tools get with each
            /// [`Call`] and the model does not see, such as who the user is.
            ///
            /// # Errors
            ///
            /// As for [`session`](Self::session).
            pub async fn session_with<C: Any + Send + Sync>(&self, context: C) -> Result<Session> {
                self.0.open(None, Some(Arc::new(context))).await
            }

            /// Go on with the session `id`, which is in the [`home`](Self::home) of this agent.
            ///
            /// # Errors
            ///
            /// As for [`session`](Self::session), and when there is no such session.
            pub async fn resume(&self, id: &SessionId) -> Result<Session> {
                self.0.open(Some(id), None).await
            }

            /// [`resume`](Self::resume) with a `context`, as [`session_with`](Self::session_with)
            /// takes one.
            ///
            /// # Errors
            ///
            /// As for [`resume`](Self::resume).
            pub async fn resume_with<C: Any + Send + Sync>(
                &self,
                id: &SessionId,
                context: C,
            ) -> Result<Session> {
                self.0.open(Some(id), Some(Arc::new(context))).await
            }

            /// Have a conversation of one message, and wait for the answer.
            ///
            /// # Errors
            ///
            /// When there is no answer, with why.
            pub async fn ask(&self, text: impl Into<String>) -> Result<Answer> {
                self.session().await?.ask(text).await
            }

            /// The same for an answer that has the shape of `T`.
            ///
            /// # Errors
            ///
            /// When there is no answer, or it does not fit.
            pub async fn ask_for<T>(&self, text: impl Into<String>) -> Result<T>
            where
                T: DeserializeOwned + JsonSchema,
            {
                self.session().await?.ask_for(text).await
            }

            /// The same, with what happens until the answer is there. The conversation ends with
            /// the [`Run`].
            ///
            /// # Errors
            ///
            /// When it cannot be started.
            pub async fn start(&self, text: impl Into<String>) -> Result<Run> {
                self.session().await?.start(text).await
            }
        }
    };
}

agent! {
    /// An agent with what most need: your tools, the skills you name, and a way to ask whoever it
    /// talks to.
    ///
    /// Each clone runs its sessions in the same `servo`.
    Agent, is_loop: false
}

agent! {
    /// An agent that has only what you give it. [`Agent`] is the same with a few commands of
    /// Servo.
    ///
    /// Without any tool the model has the programs of the system and nothing of yours.
    AgentLoop, is_loop: true
}

impl Agent {
    /// Add the skills in `folder`, which has a folder for each with a `SKILL.md`.
    #[must_use]
    pub fn skills(mut self, folder: impl Into<PathBuf>) -> Self {
        self.0.skills.push(folder.into());
        self
    }

    /// Let the model ask whoever it talks to, with its `ask-user` command, and have `handler`
    /// get the answer. The handler is dropped once the question is over, as when the run is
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
    fn new(model: String, is_loop: bool) -> Self {
        Self {
            model,
            instructions: String::new(),
            tools: Vec::new(),
            built_in: Vec::new(),
            skills: Vec::new(),
            settings: Map::new(),
            shell: Some(Shell::scratch()),
            key: Key::Usual,
            limits: Limits::default(),
            handlers: Handlers::default(),
            home: None,
            program: None,
            is_loop,
            running: Arc::default(),
        }
    }

    /// What Servo is told of it.
    fn described(&self) -> Result<DescribedAgent> {
        let mut commands = Vec::new();
        if !self.skills.is_empty() {
            commands.push(SKILL.to_owned());
        }
        if self.handlers.question.is_some() {
            commands.push(ASK_USER.to_owned());
        }
        let has_saved = !self.is_loop || self.built_in.iter().any(Part::saves);
        // A shell has programs for that.
        if has_saved && self.shell.is_none() {
            commands.push(READ.to_owned());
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
            .with_shell(self.shell.as_ref().map(Shell::described).transpose()?)
            .with_key(self.key()?);
        for part in &self.built_in {
            part.describe(&mut agent);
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
        let is_open = self.shell.as_ref().is_some_and(|shell| shell.unsandboxed);
        let user_home = is_open.then(shell::user_home).flatten();
        let program = Program::start(program, Arc::new(home), user_home).await?;
        *running = Some(Arc::clone(&program));
        Ok(program)
    }

    async fn open(&self, id: Option<&SessionId>, context: Option<Context>) -> Result<Session> {
        let described = self.described()?;
        let workspace = described.shell.as_ref();
        let workspace = workspace.and_then(|shell| shell.workspace.clone());
        let which = match (id, workspace) {
            (Some(id), _) => Which::Id(id.clone()),
            (None, Some(workspace)) => Which::New(StartSession::new(workspace)),
            (None, None) => Which::New(StartSession::chat()),
        };
        let program = self.program().await?;
        let with = With {
            limits: self.limits,
            tools: self.tools.clone().into(),
            handlers: self.handlers.clone(),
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
mod tests;
