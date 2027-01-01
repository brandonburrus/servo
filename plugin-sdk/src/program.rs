//! A plugin that is a program of its own, which Servo starts beside a session.
//!
//! ```no_run
//! use schemars::JsonSchema;
//! use serde::Deserialize;
//! use servo_agent_plugin_sdk::program::{PluginBuilder, Tool, ToolContext, join_session};
//!
//! #[derive(Deserialize, JsonSchema)]
//! struct Asked {
//!     /// The service to look up
//!     service: String,
//! }
//!
//! async fn look_up(asked: Asked, _: ToolContext) -> Result<String, std::io::Error> {
//!     Ok(format!("{} runs", asked.service))
//! }
//!
//! # async fn example() -> servo_agent_plugin_sdk::Result<()> {
//! let plugin = PluginBuilder::new("What is deployed")
//!     .tool(Tool::new("deploys", "Show what runs where", look_up).reads_only());
//! join_session(plugin).await?.closed().await;
//! # Ok(())
//! # }
//! ```

/// A message with these fields, which only its own crate can write as a struct.
macro_rules! filled {
    ($kind:ident { $($field:ident $(: $value:expr)?),* $(,)? }) => {{
        let mut it = $kind::default();
        $(it.$field = filled!(@ $field $($value)?);)*
        it
    }};
    (@ $field:ident) => { $field };
    (@ $field:ident $value:expr) => { $value };
}

mod adds;
mod connection;
mod provider;
mod sandbox;
mod session;

use std::io;
use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncWrite};

use crate::protocol::plugins::{PROTOCOL, PROTOCOL_ENV};
use crate::{Error, Result};

pub use adds::{
    Address, Before, Canvas, CanvasContext, CommandContext, HookContext, ModelRequest,
    PluginBuilder, SlashCommand, Tool, ToolCall, ToolContext, ToolResult,
};
pub use provider::{Provider, ProviderAnswer};
pub use sandbox::{OpenSandbox, Sandbox};
pub use session::{Agent, Events, Session, Store};

/// What a [`Provider`] is asked, and what it answers.
pub use crate::protocol::plugins::{
    ProviderAt, ProviderEnd, ProviderMessage, ProviderModel, ProviderPart, ProviderProblem,
    ProviderRequest, ProviderSaid, ProviderTool, ProviderUsage,
};

/// What a [`Sandbox`] is opened with, and what it answers.
pub use crate::protocol::plugins::{RUN_ENV, SandboxAt, SandboxOpened, SandboxPath};

/// What a session is asked for, and what it answers.
pub use crate::protocol::plugins::{
    AgentEnded, AskModel, ContextMessage, ContextRead, EditContext, Happened, LineRan, ModelSaid,
    PickRow, RunLine, StartAgent, StoreScope,
};

use connection::Connection;

/// Add `plugin` to the session that started this program.
///
/// It returns once the session is open, so call it within 20 seconds. From then on, standard
/// output goes to standard error, because it carries the messages. A program that ends before
/// [`Session::closed`] does is missing in its session.
///
/// # Errors
///
/// When Servo did not start this program, and when it refuses what the plugin adds.
pub async fn join_session(plugin: PluginBuilder) -> Result<Session> {
    if std::env::var_os(PROTOCOL_ENV).is_none() {
        return Err(Error::Invalid(
            "Servo starts a plugin itself: servo --plugin <folder>".to_owned(),
        ));
    }
    let (input, output) = taken().map_err(|error| Error::Process(error.to_string()))?;
    join(plugin, input, output).await
}

/// What Servo sends and where it listens, out of the way of everything else in this program
/// and of the programs that it starts.
fn taken() -> io::Result<(connection::FromServo, tokio::io::DuplexStream)> {
    let input = nix::unistd::dup(io::stdin())?;
    let output = nix::unistd::dup(io::stdout())?;
    nix::unistd::dup2_stdin(std::fs::File::open("/dev/null")?)?;
    nix::unistd::dup2_stdout(io::stderr())?;
    connection::pipes(input.into(), output.into())
}

/// Join over `input` and `output`.
async fn join(
    plugin: PluginBuilder,
    input: impl AsyncRead + Send + Unpin + 'static,
    output: impl AsyncWrite + Send + Unpin + 'static,
) -> Result<Session> {
    let (mut asked, plugin) = plugin.offered();
    asked.protocol = PROTOCOL;
    let (connection, heard) = Connection::start(input, output);
    let session = Session::new(Arc::clone(&connection));
    tokio::spawn(connection::serve(heard, session.clone(), plugin));
    session.open(connection.ask(asked).await?);
    Ok(session)
}

#[cfg(test)]
mod tests;
