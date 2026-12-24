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
    /// The tools, or those the listing is narrowed to.
    List(render::Narrow<'a>),
    /// A tool by name: its help when there are no `arguments`, a call otherwise.
    Tool {
        name: &'a str,
        arguments: Option<&'a [String]>,
    },
}

/// Why a read-only session may not call `tool`, or `None` when it may. The `manual`
/// permission mode asks about the same tools.
///
/// The protocol gives `readOnlyHint` a default of false, so a tool without it counts as
/// one that can change things. A tool tagged both read-only and destructive
/// contradicts itself and is refused.
///
/// The tags are the server's own word, and the protocol calls them hints. They
/// are enough here because the owner configured the server, or approved it when a
/// project did, and it already runs outside the sandbox. An `ask` or `deny` entry
/// for the tool still holds.
pub(crate) fn read_only_refusal(tool: &Tool) -> Option<&'static str> {
    let tags = tool.annotations.as_ref();
    let read_only = tags.and_then(|tags| tags.read_only_hint);
    let destructive = tags.and_then(|tags| tags.destructive_hint);
    match (read_only, destructive) {
        (_, Some(true)) => Some("is tagged destructiveHint: true"),
        (Some(false), _) => Some("is tagged readOnlyHint: false"),
        (None, _) => Some("has no readOnlyHint tag, so it may change things"),
        (Some(true), _) => None,
    }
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

    /// The server's tools. When their tags decide what may be called they are asked for
    /// again, and the connection that listed them is given too.
    async fn tools(
        &self,
        cwd: &Path,
        read_only: bool,
    ) -> std::result::Result<(Arc<Vec<Tool>>, Option<u64>), McpError> {
        if read_only {
            let (tools, connection) = self.server.current_tools(cwd).await?;
            Ok((tools, Some(connection)))
        } else {
            Ok((self.server.tools(cwd).await?, None))
        }
    }

    /// The listing `--help` and a bare `mcp-<server>` print.
    async fn listing(
        &self,
        cwd: &Path,
        read_only: bool,
        with_usage: bool,
        narrow: render::Narrow<'_>,
    ) -> Outcome {
        match self.tools(cwd, read_only).await {
            Ok((tools, _)) => Outcome::ok(render::tool_list_matching(
                self.server.name(),
                self.server.entry().def.transport.kind(),
                &tools,
                read_only,
                with_usage,
                narrow,
            )),
            Err(error) => Outcome::failed(&error),
        }
    }

    /// The listing a line of `--all` and `--grep <pattern>` asks for.
    fn narrowing<'a>(&self, argv: &'a [String]) -> Result<render::Narrow<'a>, McpError> {
        let mut narrow = render::Narrow::default();
        let mut words = argv.iter();
        while let Some(word) = words.next() {
            match word.as_str() {
                "--all" => narrow.all = true,
                "--grep" if narrow.grep.is_none() => {
                    let Some(pattern) = words.next() else {
                        return Err(McpError::usage(
                            "--grep needs a pattern",
                            format!("run mcp-{} --grep <pattern>", self.server.name()),
                        ));
                    };
                    narrow.grep = Some(pattern);
                }
                _ => {
                    return Err(McpError::usage(
                        "a listing takes --all and one --grep pattern",
                        format!(
                            "quote the pattern: mcp-{} --grep '<pattern>'",
                            self.server.name()
                        ),
                    ));
                }
            }
        }
        Ok(narrow)
    }

    /// Read a command line, the same way whether it runs or is only judged.
    fn read<'a>(&self, argv: &'a [String]) -> Result<Request<'a>, McpError> {
        let Some((name, rest)) = argv.split_first() else {
            return Ok(Request::List(render::Narrow::default()));
        };
        if name == "--grep" || name == "--all" {
            return self.narrowing(argv).map(Request::List);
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
    pub(crate) async fn run(
        &self,
        argv: &[String],
        stdin: Option<&[u8]>,
        cwd: &Path,
        read_only: bool,
    ) -> Outcome {
        let (name, arguments) = match self.read(argv) {
            Ok(Request::List(narrow)) => return self.listing(cwd, read_only, false, narrow).await,
            Ok(Request::Tool { name, arguments }) => (name, arguments),
            Err(error) => return Outcome::failed(&error),
        };
        let (tools, checked_on) = match self.tools(cwd, read_only).await {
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
        if read_only && let Some(why) = read_only_refusal(tool) {
            return Outcome::failed(&McpError::usage(
                format!("{name} is refused in this read-only session: it {why}"),
                format!(
                    "run mcp-{} to see which tools can be called",
                    self.server.name()
                ),
            ));
        }
        let arguments = match args::parse(&tool.input_schema, arguments, stdin) {
            Ok(arguments) => arguments,
            Err(error) => return Outcome::failed(&error),
        };
        let called = match checked_on {
            Some(connection) => self.server.call_checked(connection, name, arguments).await,
            None => self.server.call(cwd, name, arguments).await,
        };
        match called {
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

#[async_trait]
impl Command for McpCommand {
    fn spec(&self) -> CommandSpec {
        let def = &self.server.entry().def;
        let name = def.command_name();
        let help = format!(
            "{summary}\n\n\
             Usage:\n  \
             {name}                            list the server's tools\n  \
             {name} --all                      list every tool\n  \
             {name} --grep <pattern>           list tools whose name or description matches\n  \
             {name} <tool> --help              show a tool's description and input schema\n  \
             {name} <tool> --json '<object>'   call a tool with a JSON object\n  \
             {name} <tool> --json -            call a tool with a JSON object from stdin\n  \
             {name} <tool> --<property> <value>  call a tool with scalar properties\n",
            summary = def.summary(),
        );
        CommandSpec::new(name, def.summary(), help)
    }

    /// Listing changes nothing, and a tool is what its tags say it is now, because a
    /// server need not say that one changed. Reading them connects to the server as a
    /// call would, so what fails here is remembered for the call that follows.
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
        let Ok((tools, _)) = self.server.current_tools(&cwd).await else {
            return CommandEffect::Acts;
        };
        let tool = tools.iter().find(|tool| tool.name == name);
        if tool.is_some_and(|tool| read_only_refusal(tool).is_none()) {
            CommandEffect::Session
        } else {
            CommandEffect::Acts
        }
    }

    fn honors_read_only(&self) -> bool {
        true
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        self.connections
            .elicitation()
            .attach(invocation.session.clone());
        let cwd = self.connections.cwd_or(&invocation.cwd);
        let outcome = self
            .run(
                &invocation.argv,
                invocation.stdin.as_deref(),
                &cwd,
                invocation.read_only,
            )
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
        let outcome = self
            .listing(&cwd, invocation.read_only, true, render::Narrow::default())
            .await;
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
