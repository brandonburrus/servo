//! The `mcp-<server>` command the model runs.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use rmcp::model::Tool;
use servo_agent_sdk::{Command, CommandEffect, CommandIo, CommandSpec, Invocation, Result};
use tokio::io::{AsyncWrite, AsyncWriteExt};

use crate::args;
use crate::connection::{Connections, Server};
use crate::error::{Kind, McpError};
use crate::render;

/// What a run printed and how it ended.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Outcome {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

impl Outcome {
    fn ok(stdout: String) -> Self {
        Self {
            stdout,
            ..Self::default()
        }
    }

    /// A failure in the standard `error:`/`hint:` shape, with the exit code its kind
    /// calls for: 2 for a usage mistake, 1 for everything else.
    fn failed(error: &McpError) -> Self {
        Self {
            stdout: String::new(),
            stderr: format!("error: {}\nhint: {}\n", error.problem(), error.hint()),
            exit_code: if error.kind() == Kind::Usage { 2 } else { 1 },
        }
    }
}

/// What a command line asks for.
enum Request<'a> {
    /// The tools, or those that match.
    List { grep: Option<&'a str> },
    /// A tool by name: its help when there are no `arguments`, a call otherwise.
    Tool {
        name: &'a str,
        arguments: Option<&'a [String]>,
    },
}

/// One server's command.
pub(crate) struct McpCommand {
    server: Arc<Server>,
    connections: Arc<Connections>,
}

impl McpCommand {
    pub(crate) fn new(server: Arc<Server>, connections: Arc<Connections>) -> Self {
        Self {
            server,
            connections,
        }
    }

    /// The listing `--help` and a bare `mcp-<server>` print.
    async fn listing(&self, cwd: &Path, with_usage: bool, grep: Option<&str>) -> Outcome {
        match self.server.tools(cwd).await {
            Ok(tools) => Outcome::ok(render::tool_list_matching(
                self.server.name(),
                self.server.entry().def.transport.kind(),
                &tools,
                with_usage,
                grep,
            )),
            Err(error) => Outcome::failed(&error),
        }
    }

    /// Read a command line, the same way whether it runs or is only judged.
    fn read<'a>(&self, argv: &'a [String]) -> std::result::Result<Request<'a>, McpError> {
        let Some((name, rest)) = argv.split_first() else {
            return Ok(Request::List { grep: None });
        };
        if name == "--grep" {
            let Some(pattern) = rest.first() else {
                return Err(McpError::usage(
                    "--grep needs a pattern",
                    format!("run mcp-{} --grep <pattern>", self.server.name()),
                ));
            };
            if rest.len() > 1 {
                return Err(McpError::usage(
                    "--grep takes one pattern",
                    format!(
                        "quote the pattern: mcp-{} --grep '<pattern>'",
                        self.server.name()
                    ),
                ));
            }
            return Ok(Request::List {
                grep: Some(pattern),
            });
        }
        if name.starts_with('-') {
            return Err(McpError::usage(
                format!("{name} is not a tool name"),
                format!("run mcp-{} to list the server's tools", self.server.name()),
            ));
        }
        Ok(Request::Tool {
            name,
            arguments: (!is_help(rest)).then_some(rest),
        })
    }

    /// Run the command line, returning what to print rather than printing it.
    pub(crate) async fn run(&self, argv: &[String], stdin: Option<&[u8]>, cwd: &Path) -> Outcome {
        let (name, arguments) = match self.read(argv) {
            Ok(Request::List { grep }) => return self.listing(cwd, false, grep).await,
            Ok(Request::Tool { name, arguments }) => (name, arguments),
            Err(error) => return Outcome::failed(&error),
        };
        let tools = match self.server.tools(cwd).await {
            Ok(tools) => tools,
            Err(error) => return Outcome::failed(&error),
        };
        let Some(tool) = tools.iter().find(|tool| tool.name == name) else {
            return Outcome::failed(&McpError::usage(
                format!("{name} is not a tool of the {} server", self.server.name()),
                format!("run mcp-{} to list its tools", self.server.name()),
            ));
        };
        let Some(arguments) = arguments else {
            return Outcome::ok(render::tool_help(self.server.name(), tool));
        };
        let arguments = match args::parse(&tool.input_schema, arguments, stdin) {
            Ok(arguments) => arguments,
            Err(error) => return Outcome::failed(&error),
        };
        match self.server.call(cwd, name, arguments).await {
            Ok(result) => {
                let rendered = render::result(&result);
                Outcome {
                    stdout: rendered.stdout,
                    stderr: rendered.stderr,
                    exit_code: rendered.exit_code,
                }
            }
            Err(error) => Outcome::failed(&error),
        }
    }
}

/// Whether `argv` asks for help and nothing else.
fn is_help(argv: &[String]) -> bool {
    matches!(argv, [flag] if flag == "--help" || flag == "-h")
}

/// Whether the server tags `tool` as one that only reads.
///
/// The tags are the server's own word, and the protocol calls them hints. They
/// are enough here because the owner configured the server, or approved it when a
/// project did, and it already runs outside the sandbox. An `ask` or `deny` entry
/// for the tool still holds.
fn only_reads(tool: &Tool) -> bool {
    tool.annotations.as_ref().is_some_and(|tags| {
        tags.read_only_hint == Some(true) && tags.destructive_hint != Some(true)
    })
}

#[async_trait]
impl Command for McpCommand {
    fn spec(&self) -> CommandSpec {
        let def = &self.server.entry().def;
        let name = def.command_name();
        let help = format!(
            "{summary}\n\n\
             Usage:\n  \
             {name}                            list the server's tools\n  \
             {name} --grep <pattern>           list tools whose name or description matches\n  \
             {name} <tool> --help              show a tool's description and input schema\n  \
             {name} <tool> --json '<object>'   call a tool with a JSON object\n  \
             {name} <tool> --json -            call a tool with a JSON object from stdin\n  \
             {name} <tool> --<property> <value>  call a tool with scalar properties\n",
            summary = def.summary(),
        );
        CommandSpec::new(name, def.summary(), help)
    }

    /// Listing changes nothing, and a tool is what its tags say it is. Reading
    /// them connects to the server as a call would, so what fails here is
    /// remembered for the call that follows.
    async fn effect(&self, argv: &[String]) -> CommandEffect {
        if is_help(argv) {
            return CommandEffect::Session;
        }
        let name = match self.read(argv) {
            Ok(Request::Tool {
                name,
                arguments: Some(_),
            }) => name,
            Ok(_) => return CommandEffect::Session,
            Err(_) => return CommandEffect::Acts,
        };
        let Some(cwd) = self.connections.known_cwd() else {
            return CommandEffect::Acts;
        };
        let Ok(tools) = self.server.tools(&cwd).await else {
            return CommandEffect::Acts;
        };
        let tool = tools.iter().find(|tool| tool.name == name);
        if tool.is_some_and(only_reads) {
            CommandEffect::Session
        } else {
            CommandEffect::Acts
        }
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        self.connections
            .elicitation()
            .attach(invocation.session.clone());
        let cwd = self.connections.cwd_or(&invocation.cwd);
        let outcome = self
            .run(&invocation.argv, invocation.stdin.as_deref(), &cwd)
            .await;
        write(io.stdout(), &outcome.stdout).await?;
        write(io.stderr(), &outcome.stderr).await?;
        Ok(outcome.exit_code)
    }

    /// The live tool list, because it is only known once the server is connected.
    async fn help(&self, invocation: Invocation, mut io: CommandIo) -> Result<Option<i32>> {
        self.connections
            .elicitation()
            .attach(invocation.session.clone());
        let cwd = self.connections.cwd_or(&invocation.cwd);
        let outcome = self.listing(&cwd, true, None).await;
        write(io.stdout(), &outcome.stdout).await?;
        write(io.stderr(), &outcome.stderr).await?;
        Ok(Some(outcome.exit_code))
    }
}

/// A write to the host's stream failing is the one thing a command cannot report any
/// other way, so it becomes the harness error.
async fn write(sink: &mut (dyn AsyncWrite + Send + Unpin), text: &str) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    sink.write_all(text.as_bytes())
        .await
        .map_err(|error| servo_agent_sdk::Error::Other(format!("write to the host: {error}")))
}

#[cfg(test)]
mod tests;
