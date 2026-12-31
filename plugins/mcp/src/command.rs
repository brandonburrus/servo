//! The `mcp-<server>` command the model runs.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use rmcp::model::Tool;
use servo_agent_sdk::{
    Command, CommandEffect, CommandIo, CommandPreview, CommandSpec, Error, Invocation, Result,
    SessionOps,
};
use tokio::io::{AsyncWrite, AsyncWriteExt};

use crate::args;
use crate::connection::{Connections, Server};
use crate::error::{Kind, McpError};
use crate::preview::Reads;
use crate::render;
use crate::resources;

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
    /// The resources, or those the listing is narrowed to.
    Resources(render::Narrow<'a>),
    /// What the resource at an address holds.
    Read(&'a str),
    /// A tool by name: its help when there are no `arguments`, a call otherwise.
    Tool {
        name: &'a str,
        arguments: Option<&'a [String]>,
    },
}

/// Why a read-only session may not call a tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unfit {
    /// The server says that it changes things, in this tag.
    Tagged(&'static str),
    /// The server says nothing, which an entry of the owner makes up for.
    Untagged,
}

/// Why a read-only session may not call `tool` by its tags, or `None` when it may. The
/// `manual` permission mode asks about the same tools.
///
/// The protocol gives `readOnlyHint` a default of false, so a tool without it counts as
/// one that can change things. A tool tagged both read-only and destructive
/// contradicts itself and is refused.
///
/// The tags are the server's own word, and the protocol calls them hints. They
/// are enough here because the owner configured the server, or approved it when a
/// project did. An `ask` or `deny` entry
/// for the tool still holds.
fn unfit(tool: &Tool) -> Option<Unfit> {
    let tags = tool.annotations.as_ref();
    let read_only = tags.and_then(|tags| tags.read_only_hint);
    let destructive = tags.and_then(|tags| tags.destructive_hint);
    match (read_only, destructive) {
        (_, Some(true)) => Some(Unfit::Tagged("destructiveHint: true")),
        (Some(false), _) => Some(Unfit::Tagged("readOnlyHint: false")),
        (None, _) => Some(Unfit::Untagged),
        (Some(true), _) => None,
    }
}

/// What a read-only session goes by: the tags, and the entries of its owner.
pub(crate) struct Hold {
    command: String,
    session: Option<Arc<dyn SessionOps>>,
}

impl Hold {
    /// Why `tool` may not be called with `arguments`, or `None` when it may.
    fn refusal(&self, tool: &Tool, arguments: &[String]) -> Option<Unfit> {
        unfit(tool).filter(|why| *why != Unfit::Untagged || !self.vouched(&tool.name, arguments))
    }

    /// Whether the listing marks `tool`. One empty argument stands for the call that
    /// nobody made yet, so that an entry such as `mcp-hub search *` counts. An entry that
    /// names arguments does not: only the call shows whether it covers them.
    fn marks(&self, tool: &Tool) -> bool {
        self.refusal(tool, &[String::new()]).is_some()
    }

    /// Whether the owner spelled this tool out in an `allow` entry that covers the call.
    fn vouched(&self, tool: &str, arguments: &[String]) -> bool {
        let Some(session) = &self.session else {
            return false;
        };
        let mut argv = vec![self.command.clone(), tool.to_owned()];
        argv.extend_from_slice(arguments);
        session.allowed_by_name(&argv)
    }

    fn error(&self, tool: &str, why: Unfit) -> McpError {
        let listing = || format!("run {} to see which tools can be called", self.command);
        let (why, hint) = match why {
            Unfit::Tagged(tag) => (format!("is tagged {tag}"), listing()),
            Unfit::Untagged => (
                "has no readOnlyHint tag, so it may change things".to_owned(),
                if can_be_named(tool) {
                    format!(
                        "the user can allow it with \"{} {tool}\": \"allow\" in \
                         permissions.commands",
                        self.command
                    )
                } else {
                    listing()
                },
            ),
        };
        McpError::usage(
            format!("{tool} is refused in this read-only session: it {why}"),
            hint,
        )
    }
}

/// Whether an entry can spell `tool` out. The name is the server's own text, so one that
/// an entry would read as something else is not offered for the owner to copy.
fn can_be_named(tool: &str) -> bool {
    !tool.is_empty()
        && tool
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c))
}

/// One server's command.
pub(crate) struct McpCommand {
    server: Arc<Server>,
    connections: Arc<Connections>,
    /// What a session with only this command has read of the items it may change.
    reads: Reads,
}

impl McpCommand {
    pub(crate) fn new(server: Arc<Server>, connections: Arc<Connections>) -> Self {
        Self {
            server,
            connections,
            reads: Reads::default(),
        }
    }

    /// What holds `invocation` back, when it comes from a read-only session.
    fn hold(&self, invocation: &Invocation) -> Option<Hold> {
        invocation.read_only.then(|| Hold {
            command: self.server.entry().def.command_name(),
            session: invocation.session.clone(),
        })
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
        hold: Option<&Hold>,
        with_usage: bool,
        narrow: render::Narrow<'_>,
    ) -> Outcome {
        let (tools, _) = match self.tools(cwd, hold.is_some()).await {
            Ok(tools) => tools,
            Err(error) => return Outcome::failed(&error),
        };
        // The first time it is not known yet, and the tools are no less for it.
        if self.server.unknown() {
            let _ = self.server.current_offers(cwd).await;
        }
        Outcome::ok(render::tool_list_matching(
            self.server.name(),
            self.server.entry().def.transport.kind(),
            (&tools, self.server.offers().resources.len()),
            &|tool| hold.is_some_and(|hold| hold.marks(tool)),
            with_usage,
            narrow,
        ))
    }

    async fn resources(&self, cwd: &Path, narrow: render::Narrow<'_>) -> Outcome {
        match self.server.current_offers(cwd).await {
            Ok(offers) => Outcome::ok(render::resource_list(
                self.server.name(),
                &offers.resources,
                narrow,
            )),
            Err(error) => Outcome::failed(&error),
        }
    }

    async fn read_resource(&self, cwd: &Path, address: &str) -> Outcome {
        match self.server.read(cwd, address).await {
            Ok(answer) => {
                let mut text = resources::text(&answer.contents);
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                Outcome::ok(text)
            }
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
        if name == "--resources" {
            return self.narrowing(rest).map(Request::Resources);
        }
        if name == "--read" {
            let [address] = rest else {
                return Err(McpError::usage(
                    "--read takes one address",
                    format!("run mcp-{} --resources to see them", self.server.name()),
                ));
            };
            return Ok(Request::Read(address));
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
        hold: Option<&Hold>,
    ) -> Outcome {
        let (name, arguments) = match self.read(argv) {
            Ok(Request::List(narrow)) => return self.listing(cwd, hold, false, narrow).await,
            Ok(Request::Resources(narrow)) => return self.resources(cwd, narrow).await,
            Ok(Request::Read(address)) => return self.read_resource(cwd, address).await,
            Ok(Request::Tool { name, arguments }) => (name, arguments),
            Err(error) => return Outcome::failed(&error),
        };
        let (tools, checked_on) = match self.tools(cwd, hold.is_some()).await {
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
        if let Some(hold) = hold
            && let Some(why) = hold.refusal(tool, arguments)
        {
            return Outcome::failed(&hold.error(name, why));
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
             {name} --resources                list what can be read, with --grep and --all too\n  \
             {name} --read <address>           read one resource\n  \
             {name} <tool> --help              show a tool's description and input schema\n  \
             {name} <tool> --json '<object>'   call a tool with a JSON object\n  \
             {name} <tool> --json -            call a tool with a JSON object from stdin\n  \
             {name} <tool> --<property> <value>  call a tool with scalar properties\n",
            summary = def.summary(),
        );
        CommandSpec::new(name, def.summary(), help)
    }

    /// A program on this machine can have it as well, and may run already.
    fn has_network(&self) -> bool {
        true
    }

    /// Listing and reading a resource change nothing, and a tool is what its tags say it is now, because a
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
        match tools.iter().find(|tool| tool.name == name).map(unfit) {
            Some(None) => CommandEffect::Session,
            Some(Some(_)) => CommandEffect::Writes,
            None => CommandEffect::Acts,
        }
    }

    fn honors_read_only(&self) -> bool {
        true
    }

    async fn preview(&self, argv: &[String], stdin: &[u8]) -> Result<Option<CommandPreview>> {
        let told =
            |error: &McpError| Error::Invalid(format!("{}: {}", error.problem(), error.hint()));
        let request = self.read(argv).map_err(|error| told(&error))?;
        let (
            Request::Tool {
                name,
                arguments: Some(arguments),
            },
            Some(cwd),
        ) = (request, self.connections.known_cwd())
        else {
            return Ok(None);
        };
        let tools = self
            .server
            .tools(&cwd)
            .await
            .map_err(|error| told(&error))?;
        let Some(tool) = tools.iter().find(|tool| tool.name == name) else {
            let server = self.server.name();
            return Err(Error::Invalid(format!(
                "{name} is not a tool of the {server} server"
            )));
        };
        let stdin = (!stdin.is_empty()).then_some(stdin);
        let arguments = args::parse(&tool.input_schema, arguments, stdin);
        let arguments = arguments.map_err(|error| told(&error))?;
        let question = format!(
            "Send this change through the {} MCP server?",
            self.server.name()
        );
        let about = self.reads.about(name, &arguments);
        Ok(Some(CommandPreview::new(question, about)))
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
                self.hold(&invocation).as_ref(),
            )
            .await;
        let session = invocation.session.as_ref();
        if outcome.exit_code == 0 && session.is_some_and(|it| it.only_command().is_some()) {
            self.reads.note(&invocation.argv, &outcome.stdout);
        }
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
            .listing(
                &cwd,
                self.hold(&invocation).as_ref(),
                true,
                render::Narrow::default(),
            )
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
