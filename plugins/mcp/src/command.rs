//! The `mcp-<server>` command the model runs.

use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use rmcp::model::{CallToolResult, ReadResourceResult, Tool};
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::helpers::flags;
use servo_agent_plugin_sdk::{
    Command, CommandEffect, CommandIo, CommandPreview, CommandSpec, Error, Invocation, Result,
    SessionOps,
};
use tokio::io::{AsyncWrite, AsyncWriteExt};

use crate::connection::{Connections, Server};
use crate::error::{Kind, McpError};
use crate::pictures::{self, Seen, Sent};
use crate::preview::Reads;
use crate::render;
use crate::resources;
use crate::views::{Views, apps};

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

/// What a run got, before it is known which of the pictures in it the model sees.
pub(crate) enum Answer {
    /// Something Servo says, which has none.
    Said(Outcome),
    Called(Box<Called>),
    Read(ReadResourceResult),
}

/// A call that the server answered.
pub(crate) struct Called {
    pub(crate) tool: Tool,
    pub(crate) arguments: Map<String, Value>,
    pub(crate) result: CallToolResult,
}

impl From<Outcome> for Answer {
    fn from(outcome: Outcome) -> Self {
        Self::Said(outcome)
    }
}

impl Answer {
    fn pictures(&self) -> Vec<Sent<'_>> {
        match self {
            Self::Said(_) => Vec::new(),
            Self::Called(called) => pictures::of_result(&called.result),
            Self::Read(answer) => pictures::of_contents(&answer.contents),
        }
    }

    /// What to print, with what became of each picture.
    pub(crate) fn printed(self, seen: &[Seen]) -> Outcome {
        match self {
            Self::Said(outcome) => outcome,
            Self::Called(called) => {
                let rendered = render::result(&called.result, seen);
                Outcome {
                    stdout: rendered.stdout,
                    stderr: rendered.stderr,
                    exit_code: rendered.exit_code,
                }
            }
            Self::Read(answer) => {
                let mut text = resources::text(&answer.contents, seen);
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                Outcome::ok(text)
            }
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

/// Whether a call of `tool` can change something, by its tags.
pub(crate) fn may_change(tool: &Tool) -> bool {
    unfit(tool).is_some()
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
    /// The server's instructions as they were last printed.
    told: Mutex<Option<String>>,
    /// What keeps the pages that come with its tools, where an app can show them.
    views: Option<Arc<Views>>,
}

impl McpCommand {
    pub(crate) fn new(server: Arc<Server>, connections: Arc<Connections>) -> Self {
        Self {
            server,
            connections,
            reads: Reads::default(),
            told: Mutex::default(),
            views: None,
        }
    }

    pub(crate) fn with_views(mut self, views: Option<Arc<Views>>) -> Self {
        self.views = views;
        self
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
        read_only: bool,
    ) -> std::result::Result<(Arc<Vec<Tool>>, Option<u64>), McpError> {
        if read_only {
            let (tools, connection) = self.server.current_tools().await?;
            Ok((tools, Some(connection)))
        } else {
            Ok((self.server.tools().await?, None))
        }
    }

    /// The server's instructions, when they were not printed yet.
    async fn untold(&self) -> Option<String> {
        let text = self.server.instructions().await?;
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        (told.as_ref() != Some(&text)).then(|| told.insert(text).clone())
    }

    /// The listing `--help` and a bare `mcp-<server>` print.
    async fn listing(
        &self,
        hold: Option<&Hold>,
        with_usage: bool,
        narrow: render::Narrow<'_>,
    ) -> Outcome {
        let (tools, _) = match self.tools(hold.is_some()).await {
            Ok(tools) => tools,
            Err(error) => return Outcome::failed(&error),
        };
        // Those that are only for a page are nothing that the model can call.
        let tools: Vec<Tool> = tools
            .iter()
            .filter(|tool| apps::is_for_model(tool))
            .cloned()
            .collect();
        // The first time it is not known yet, and the tools are no less for it.
        if self.server.unknown() {
            let _ = self.server.current_offers().await;
        }
        // A search has them only when they are new to the reader, as any other run does.
        let instructions = match narrow.grep {
            Some(_) => None,
            None => self.server.instructions().await,
        };
        if instructions.is_some() {
            *self.told.lock().unwrap_or_else(PoisonError::into_inner) = instructions.clone();
        }
        Outcome::ok(render::tool_list_matching(
            self.server.name(),
            self.server.entry().def.transport.kind(),
            (
                &tools,
                self.server.offers().resources.len(),
                instructions.as_deref(),
            ),
            &|tool| hold.is_some_and(|hold| hold.marks(tool)),
            with_usage,
            narrow,
        ))
    }

    async fn resources(&self, narrow: render::Narrow<'_>) -> Outcome {
        match self.server.current_offers().await {
            Ok(offers) => Outcome::ok(render::resource_list(
                self.server.name(),
                &offers.resources,
                narrow,
            )),
            Err(error) => Outcome::failed(&error),
        }
    }

    async fn read_resource(&self, address: &str) -> Answer {
        match self.server.read(address).await {
            Ok(answer) => Answer::Read(answer),
            Err(error) => Outcome::failed(&error).into(),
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

    /// Run the command line of the model, returning what came rather than printing it.
    #[cfg(test)]
    pub(crate) async fn run(
        &self,
        argv: &[String],
        stdin: Option<&[u8]>,
        hold: Option<&Hold>,
    ) -> Answer {
        self.run_for(argv, stdin, hold, &|_| false).await
    }

    /// The same, for a page of this server when `is_of_view` says so of the tool.
    async fn run_for(
        &self,
        argv: &[String],
        stdin: Option<&[u8]>,
        hold: Option<&Hold>,
        is_of_view: &(dyn Fn(&str) -> bool + Sync),
    ) -> Answer {
        let (name, arguments) = match self.read(argv) {
            Ok(Request::List(narrow)) => return self.listing(hold, false, narrow).await.into(),
            Ok(Request::Resources(narrow)) => return self.resources(narrow).await.into(),
            Ok(Request::Read(address)) => return self.read_resource(address).await,
            Ok(Request::Tool { name, arguments }) => (name, arguments),
            Err(error) => return Outcome::failed(&error).into(),
        };
        let (tools, checked_on) = match self.tools(hold.is_some()).await {
            Ok(tools) => tools,
            Err(error) => return Outcome::failed(&error).into(),
        };
        let Some(tool) = tools.iter().find(|tool| tool.name == name) else {
            return Outcome::failed(&McpError::usage(
                format!("{name} is not a tool of the {} server", self.server.name()),
                format!("run mcp-{} to list its tools", self.server.name()),
            ))
            .into();
        };
        if !apps::is_for_model(tool) && !is_of_view(name) {
            let server = self.server.name();
            return Outcome::failed(&McpError::usage(
                format!("{name} is only for the view that the {server} server shows the user"),
                format!("run mcp-{server} to list the tools that you can call"),
            ))
            .into();
        }
        let Some(arguments) = arguments else {
            return Outcome::ok(render::tool_help(self.server.name(), tool)).into();
        };
        if let Some(hold) = hold
            && let Some(why) = hold.refusal(tool, arguments)
        {
            return Outcome::failed(&hold.error(name, why)).into();
        }
        let arguments =
            match flags::parse(&tool.input_schema, arguments, stdin).map_err(McpError::from) {
                Ok(arguments) => arguments,
                Err(error) => return Outcome::failed(&error).into(),
            };
        let given = arguments.clone();
        let called = match checked_on {
            Some(connection) => self.server.call_checked(connection, name, given).await,
            None => self.server.call(name, given).await,
        };
        match called {
            Ok(result) => Answer::Called(Box::new(Called {
                tool: tool.clone(),
                arguments,
                result,
            })),
            Err(error) => Outcome::failed(&error).into(),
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
        let summary = def.summary();
        let help = format!(
            "{summary}\n\nUsage:\n  {name} {:27}  list the server's tools\n{}",
            "",
            render::usage(&name)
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
        if !self.connections.knows_cwd() {
            return CommandEffect::Acts;
        }
        let Ok((tools, _)) = self.server.current_tools().await else {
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
        let Request::Tool {
            name,
            arguments: Some(arguments),
        } = request
        else {
            return Ok(None);
        };
        if !self.connections.knows_cwd() {
            return Ok(None);
        }
        let tools = self.server.tools().await.map_err(|error| told(&error))?;
        let Some(tool) = tools.iter().find(|tool| tool.name == name) else {
            let server = self.server.name();
            return Err(Error::Invalid(format!(
                "{name} is not a tool of the {server} server"
            )));
        };
        let stdin = (!stdin.is_empty()).then_some(stdin);
        let arguments = flags::parse(&tool.input_schema, arguments, stdin).map_err(McpError::from);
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
        self.connections.called_from(&invocation.cwd);
        let hold = self.hold(&invocation);
        let stdin = invocation.stdin.as_deref();
        let views = self.views.as_ref();
        let of_view = views.and_then(|it| it.taken(&invocation, self.server.name()));
        let is_of_view = |tool: &str| of_view.as_ref().is_some_and(|it| it.tool == tool);
        let run = self.run_for(&invocation.argv, stdin, hold.as_ref(), &is_of_view);
        let answer = tokio::select! {
            answer = run => answer,
            () = invocation.cancel.cancelled() => {
                self.server.abandoned().await;
                return Err(Error::Other("the call was cancelled".to_owned()));
            }
        };
        let seen = tokio::select! {
            seen = pictures::show(answer.pictures(), &mut io) => seen,
            () = invocation.cancel.cancelled() => {
                return Err(Error::Other("the call was cancelled".to_owned()));
            }
        };
        let mut told = None;
        if let (Answer::Called(called), Some(views)) = (&answer, views) {
            if let Some(of) = of_view.as_ref().filter(|it| it.tool == called.tool.name) {
                views.hand(of, &called.result);
            } else {
                told = tokio::select! {
                    told = views.came(&invocation, &self.server, called) => told,
                    () = invocation.cancel.cancelled() => None,
                };
            }
        }
        let mut outcome = answer.printed(&seen);
        outcome.stderr.extend(told);
        let session = invocation.session.as_ref();
        if outcome.exit_code == 0 && session.is_some_and(|it| it.only_command().is_some()) {
            self.reads.note(&invocation.argv, &outcome.stdout);
        }
        write(io.stdout(), &outcome.stdout).await?;
        write(io.stderr(), &outcome.stderr).await?;
        // Beside the output and not in it, which another program may read. What a page calls
        // does not reach the model.
        if session.is_some()
            && of_view.is_none()
            && let Some(text) = self.untold().await
        {
            let text = render::instructions_beside(self.server.name(), &text);
            write(io.stderr(), &text).await?;
        }
        Ok(outcome.exit_code)
    }

    /// The live tool list, because it is only known once the server is connected.
    async fn help(&self, invocation: Invocation, mut io: CommandIo) -> Result<Option<i32>> {
        self.connections
            .elicitation()
            .attach(invocation.session.clone());
        self.connections.called_from(&invocation.cwd);
        let outcome = self
            .listing(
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
    sink.write_all(text.as_bytes()).await.map_err(|error| {
        servo_agent_plugin_sdk::Error::Other(format!("write to the host: {error}"))
    })
}

#[cfg(test)]
mod tests;
