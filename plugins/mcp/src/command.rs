//! The `mcp-<server>` command the model runs.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{Command, CommandIo, CommandSpec, Invocation, Result};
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
    async fn listing(&self, cwd: &Path, with_usage: bool, narrow: render::Narrow<'_>) -> Outcome {
        match self.server.tools(cwd).await {
            Ok(tools) => Outcome::ok(render::tool_list_matching(
                self.server.name(),
                self.server.entry().def.transport.kind(),
                &tools,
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

    /// Run the command line, returning what to print rather than printing it.
    pub(crate) async fn run(&self, argv: &[String], stdin: Option<&[u8]>, cwd: &Path) -> Outcome {
        let Some((name, rest)) = argv.split_first() else {
            return self.listing(cwd, false, render::Narrow::default()).await;
        };
        if name == "--grep" || name == "--all" {
            return match self.narrowing(argv) {
                Ok(narrow) => self.listing(cwd, false, narrow).await,
                Err(error) => Outcome::failed(&error),
            };
        }
        if name.starts_with('-') {
            return Outcome::failed(&McpError::usage(
                format!("{name} is not a tool name"),
                format!("run mcp-{} to list the server's tools", self.server.name()),
            ));
        }
        let tools = match self.server.tools(cwd).await {
            Ok(tools) => tools,
            Err(error) => return Outcome::failed(&error),
        };
        let Some(tool) = tools.iter().find(|tool| tool.name == name.as_str()) else {
            return Outcome::failed(&McpError::usage(
                format!("{name} is not a tool of the {} server", self.server.name()),
                format!("run mcp-{} to list its tools", self.server.name()),
            ));
        };
        if matches!(rest, [flag] if flag == "--help" || flag == "-h") {
            return Outcome::ok(render::tool_help(self.server.name(), tool));
        }
        let arguments = match args::parse(&tool.input_schema, rest, stdin) {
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
        let outcome = self.listing(&cwd, true, render::Narrow::default()).await;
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
