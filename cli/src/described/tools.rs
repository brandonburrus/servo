//! The commands that run in the program that described the agent.

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::helpers::flags::{self, Misuse, Part};
use servo_agent_plugin_sdk::helpers::words::line;
use servo_agent_plugin_sdk::protocol::rpc::DescribedTool;
use servo_agent_plugin_sdk::{
    Command, CommandEffect, CommandIo, CommandPreview, CommandSpec, Error, GivenAgent, Invocation,
    Manifest, Plugin, PluginConfig, ProgramLink, Registry, Result,
};
use tokio::io::AsyncWriteExt as _;

use super::hooks;
use crate::answer::AnswerSchema;

/// The id of the plugin. Nothing in a config is for it.
const PLUGIN_ID: &str = "described";

/// The most characters of what a flag is for on one line of a help text.
const ABOUT_MOST: usize = 100;

pub(super) struct Tools(pub(super) GivenAgent);

#[async_trait]
impl Plugin for Tools {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            PLUGIN_ID,
            env!("CARGO_PKG_VERSION"),
            "Runs the tools and the hooks of the program that built the agent.",
        )
        .with_hook_timeout_s(hooks::TIMEOUT_S)
    }

    async fn register(&self, registry: &mut Registry, _config: &PluginConfig) -> Result<()> {
        let agent = self.0.described();
        for tool in &agent.tools {
            let command = ToolCommand::new(tool, self.0.program().clone())?;
            registry.command(Arc::new(command));
        }
        hooks::register(registry, &agent.hooks, self.0.program(), "this program");
        Ok(())
    }
}

/// What a tool takes, with the check that arguments fit it.
pub(super) struct Input {
    schema: Map<String, Value>,
    compiled: AnswerSchema,
}

impl Input {
    /// What `schema` says, or why it cannot be the input of a tool.
    pub(super) fn of(schema: &Map<String, Value>) -> std::result::Result<Self, String> {
        let kind = schema.get("type").and_then(Value::as_str);
        if !schema.is_empty() && kind != Some("object") {
            return Err("is not the schema of an object".to_owned());
        }
        let properties = schema.get("properties").and_then(Value::as_object);
        if properties.is_some_and(|properties| properties.contains_key("json")) {
            return Err("has a parameter named json, which --json is taken for".to_owned());
        }
        let compiled =
            AnswerSchema::of(schema.clone()).map_err(|fail| format!("cannot be used: {fail}"))?;
        Ok(Self {
            schema: schema.clone(),
            compiled,
        })
    }

    /// The arguments that `argv` says, when they fit.
    fn read(
        &self,
        argv: &[String],
        stdin: Option<&[u8]>,
    ) -> std::result::Result<Map<String, Value>, String> {
        let told = |misuse: Misuse| format!("{}\nhint: {}", misuse.problem(), misuse.hint());
        let arguments = flags::parse(&self.schema, argv, stdin).map_err(told)?;
        let fits = self.compiled.fits(Value::Object(arguments.clone()));
        fits.map_err(|errors| {
            let errors: Vec<String> = errors.iter().map(ToString::to_string).collect();
            format!("{}\nhint: --help says what it takes", errors.join("\n"))
        })?;
        Ok(arguments)
    }
}

/// One tool with nothing below it.
struct Leaf {
    input: Input,
    asks: bool,
    reads: bool,
    help: String,
}

impl Leaf {
    fn of(tool: &DescribedTool, called: &str, asks: bool, reads: bool) -> Result<Self> {
        let input = Input::of(&tool.input)
            .map_err(|why| Error::Invalid(format!("the input of the tool {called} {why}")))?;
        let mut help = format!("{called}\n\n{}\n", tool.about.trim());
        help.push_str(&flags::help(&tool.input, |part, text| match part {
            Part::About => line(text, ABOUT_MOST),
            _ => text.to_owned(),
        }));
        Ok(Self {
            input,
            asks,
            reads,
            help,
        })
    }
}

enum Shape {
    Leaf(Leaf),
    Group(Vec<(String, Leaf)>),
}

pub(crate) struct ToolCommand {
    spec: CommandSpec,
    shape: Shape,
    program: ProgramLink,
    /// Whether a read-only session is without it.
    needs_writing: bool,
}

impl ToolCommand {
    /// The tool of a plugin in somebody's project, which a read-only session has only when all
    /// of it reads.
    pub(crate) fn of_a_plugin(tool: &DescribedTool, program: ProgramLink) -> Result<Self> {
        let mut command = Self::new(tool, program)?;
        command.needs_writing = !match &command.shape {
            Shape::Leaf(leaf) => leaf.reads,
            Shape::Group(below) => below.iter().all(|(_, leaf)| leaf.reads),
        };
        Ok(command)
    }

    pub(crate) fn new(tool: &DescribedTool, program: ProgramLink) -> Result<Self> {
        let summary = tool
            .about
            .lines()
            .map(str::trim)
            .find(|text| !text.is_empty());
        let summary = summary.unwrap_or_default();
        if tool.subtools.is_empty() {
            let leaf = Leaf::of(tool, &tool.name, tool.asks, tool.reads)?;
            return Ok(Self {
                spec: CommandSpec::new(&tool.name, summary, &leaf.help),
                shape: Shape::Leaf(leaf),
                program,
                needs_writing: false,
            });
        }
        let below = tool.subtools.iter().map(|subtool| {
            let called = format!("{} {}", tool.name, subtool.name);
            Ok((
                subtool.name.clone(),
                Leaf::of(
                    subtool,
                    &called,
                    tool.asks || subtool.asks,
                    tool.reads || subtool.reads,
                )?,
            ))
        });
        let below = below.collect::<Result<Vec<_>>>()?;
        let mut help = format!("{} <subcommand>\n\n{}\n\n", tool.name, tool.about.trim());
        help.push_str("Subcommands:\n");
        let width = tool.subtools.iter().map(|subtool| subtool.name.len()).max();
        for subtool in &tool.subtools {
            let about = line(&subtool.about, ABOUT_MOST);
            let width = width.unwrap_or_default();
            let _ = writeln!(help, "  {:<width$}  {about}", subtool.name);
        }
        let _ = writeln!(
            help,
            "\n`{} <subcommand> --help` says what one takes.",
            tool.name
        );
        let spec = below.iter().fold(
            CommandSpec::new(&tool.name, summary, help),
            |spec, (name, leaf)| spec.with_subcommand(name, &leaf.help),
        );
        Ok(Self {
            spec,
            shape: Shape::Group(below),
            program,
            needs_writing: false,
        })
    }

    /// The tool that `argv` is for, with its name below this one and its own arguments.
    fn find<'a>(&self, argv: &'a [String]) -> Option<(&Leaf, Option<&'a str>, &'a [String])> {
        match &self.shape {
            Shape::Leaf(leaf) => Some((leaf, None, argv)),
            Shape::Group(below) => {
                let (first, rest) = argv.split_first()?;
                let (_, leaf) = below.iter().find(|(name, _)| name == first)?;
                Some((leaf, Some(first), rest))
            }
        }
    }

    /// What it prints, what it says went wrong, and how it exits.
    async fn run(&self, invocation: &Invocation) -> (String, String, i32) {
        let Some((leaf, below, argv)) = self.find(&invocation.argv) else {
            return match invocation.argv.first() {
                None => (self.spec.help.clone(), String::new(), 0),
                Some(other) => {
                    let name = &self.spec.name;
                    let problem = format!(
                        "error: {name} has no subcommand {other}\nhint: {name} --help lists them\n"
                    );
                    (String::new(), problem, 2)
                }
            };
        };
        let arguments = match leaf.input.read(argv, invocation.stdin.as_deref()) {
            Ok(arguments) => arguments,
            Err(problem) => return (String::new(), format!("error: {problem}\n"), 2),
        };
        let ran = self
            .program
            .run(&self.spec.name, below, arguments, &invocation.cancel);
        let ended = |text: String| match text.is_empty() || text.ends_with('\n') {
            true => text,
            false => format!("{text}\n"),
        };
        match ran.await {
            Ok(done) if done.is_error => (String::new(), ended(done.text), 1),
            Ok(done) => (ended(done.text), String::new(), 0),
            Err(error) => (String::new(), format!("error: {}\n", error.message()), 1),
        }
    }
}

#[async_trait]
impl Command for ToolCommand {
    fn spec(&self) -> CommandSpec {
        self.spec.clone()
    }

    /// What the tool does happens in the developer's program, which may reach anything.
    fn has_network(&self) -> bool {
        true
    }

    async fn effect(&self, argv: &[String]) -> CommandEffect {
        match self.find(argv) {
            Some((leaf, ..)) if leaf.reads => CommandEffect::Session,
            _ => CommandEffect::Acts,
        }
    }

    fn always_asks(&self, argv: &[String]) -> bool {
        // The host answers these two itself, with the help.
        let asks_help = argv.len() == 1 && (argv[0] == "--help" || argv[0] == "-h")
            || self.spec.subcommand_help(argv).is_some();
        !asks_help && self.find(argv).is_some_and(|(leaf, ..)| leaf.asks)
    }

    /// The arguments as the program will get them. A call that does not fit asks nobody.
    async fn preview(&self, argv: &[String], stdin: &[u8]) -> Result<Option<CommandPreview>> {
        let Some((leaf, below, argv)) = self.find(argv) else {
            return Ok(None);
        };
        let stdin = (!stdin.is_empty()).then_some(stdin);
        let arguments = leaf.input.read(argv, stdin).map_err(Error::Invalid)?;
        let mut name = self.spec.name.clone();
        if let Some(below) = below {
            let _ = write!(name, " {below}");
        }
        let about = arguments.iter().map(|(name, value)| match value {
            Value::String(text) => format!("{name}: {text}"),
            value => format!("{name}: {value}"),
        });
        Ok(Some(CommandPreview::new(
            format!("Run {name}?"),
            about.collect(),
        )))
    }

    /// What a tool of an agent in code does is its program's to say, and nothing of the
    /// workspace is Servo's then.
    fn honors_read_only(&self) -> bool {
        !self.needs_writing
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let (out, problem, exit) = self.run(&invocation).await;
        let out = io.stdout().write_all(out.as_bytes()).await;
        let err = io.stderr().write_all(problem.as_bytes()).await;
        out.and(err)
            .map_err(|error| Error::Other(format!("could not write the output: {error}")))?;
        Ok(exit)
    }
}
