//! The command line, parsed by hand.
//!
//! `lexopt` only tells us which token came next; the grammar below is the
//! product surface, so it is written out rather than generated. Every failure
//! here is a usage error: two lines, `error:` and `hint:`, exit 2.

use std::ffi::OsString;
use std::fmt;

use lexopt::prelude::*;

/// What the user asked for, fully resolved.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    /// Bare `servo`: the terminal frontend.
    Tui,
    Run(RunArgs),
    Resume {
        id: Option<String>,
    },
    Sessions {
        all: bool,
        json: bool,
    },
    Plugins {
        json: bool,
    },
    Inspect(InspectArgs),
    Cmd(Vec<String>),
    /// `-h`, `--help`, or `help [command]`: which text to print.
    Help(HelpTopic),
}

/// The command a help text belongs to.
///
/// Help is progressive disclosure, not one page: `servo --help` is the index a
/// model can afford to read, and a command's options appear only when its own
/// `--help` is asked for. The text is product surface, so each one is written
/// out here rather than generated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HelpTopic {
    Root,
    Run,
    Resume,
    Sessions,
    Plugins,
    Inspect,
    InspectRequest,
    Cmd,
}

/// `servo run`: one task, headless.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RunArgs {
    pub task: Task,
    /// Write every event as a JSON line to stdout instead of a summary.
    pub events_jsonl: bool,
    /// Accepted and remembered; the built-in provider does not stream yet.
    pub no_stream: bool,
    /// Suppress progress lines on stderr.
    pub quiet: bool,
    /// `-m/--model`, which outranks the config layers.
    pub model: Option<String>,
}

/// Where the task text comes from.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) enum Task {
    /// Nothing was given.
    #[default]
    Missing,
    Text(String),
    /// `-`: read it from stdin.
    Stdin,
}

/// The two `inspect` forms.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum InspectArgs {
    SystemPrompt { json: bool },
    Request { session: String, seq: u64 },
}

/// A usage error, rendered the way every other servo error is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fail {
    problem: String,
    hint: String,
}

impl Fail {
    pub(crate) fn new(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: hint.into(),
        }
    }

    pub(crate) fn print(&self) {
        eprintln!("error: {}", self.problem);
        eprintln!("  hint: {}", self.hint);
    }
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.problem)
    }
}

impl From<lexopt::Error> for Fail {
    fn from(error: lexopt::Error) -> Self {
        let hint = match &error {
            lexopt::Error::UnexpectedOption(_)
            | lexopt::Error::UnexpectedArgument(_)
            | lexopt::Error::UnexpectedValue { .. }
            | lexopt::Error::ParsingFailed { .. } => {
                "run `servo --help`, then `servo <command> --help` for its options"
            }
            lexopt::Error::MissingValue { .. } => "give it a value",
            lexopt::Error::NonUnicodeValue(_) | lexopt::Error::Custom(_) => {
                "values have to be text"
            }
        };
        Self::new(error.to_string(), hint)
    }
}

/// Parse the arguments after `argv[0]`.
pub(crate) fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, Fail> {
    let mut parser = lexopt::Parser::from_args(args);
    let Some(arg) = parser.next()? else {
        return Ok(Command::Tui);
    };
    let name = match arg {
        Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::Root)),
        Value(value) => value,
        other => return Err(other.unexpected().into()),
    };
    let name = name
        .into_string()
        .map_err(|_| Fail::new("a command has to be text", "run `servo --help`"))?;
    match name.as_str() {
        "run" => run_args(&mut parser),
        "resume" => resume_args(&mut parser),
        "sessions" => sessions_args(&mut parser),
        "plugins" => plugins_args(&mut parser),
        "inspect" => inspect_args(&mut parser),
        "cmd" => cmd_args(&mut parser),
        "help" => help_args(&mut parser),
        other => Err(Fail::new(
            format!("`{other}` is not a command"),
            "run `servo --help` to see the commands",
        )),
    }
}

fn run_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut args = RunArgs {
        task: Task::Missing,
        events_jsonl: false,
        no_stream: false,
        quiet: false,
        model: None,
    };
    while let Some(arg) = parser.next()? {
        match arg {
            Short('q') | Long("quiet") => args.quiet = true,
            Long("no-stream") => args.no_stream = true,
            Long("events") => {
                let value = parser.value()?.into_string().map_err(|_| {
                    Fail::new("`--events` takes text", "the only format is `jsonl`")
                })?;
                if value != "jsonl" {
                    return Err(Fail::new(
                        format!("`--events {value}` is not a format"),
                        "the only format is `jsonl`",
                    ));
                }
                args.events_jsonl = true;
            }
            Short('m') | Long("model") => {
                let value = parser.value()?.into_string().map_err(|_| {
                    Fail::new(
                        "`--model` takes text",
                        "use `provider/model`, or just `model`",
                    )
                })?;
                args.model = Some(value);
            }
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::Run)),
            Value(value) => {
                if args.task != Task::Missing {
                    return Err(Fail::new(
                        "`run` takes one task",
                        "quote a task with spaces, or pass `-` to read it from stdin",
                    ));
                }
                let value = value.into_string().map_err(|_| {
                    Fail::new("the task has to be text", "pass `-` to read it from stdin")
                })?;
                args.task = if value == "-" {
                    Task::Stdin
                } else {
                    Task::Text(value)
                };
            }
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Run(args))
}

fn resume_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut id = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::Resume)),
            Value(value) => {
                if id.is_some() {
                    return Err(Fail::new(
                        "`resume` takes one session id",
                        "the id is what `servo sessions` prints",
                    ));
                }
                id = Some(value.into_string().map_err(|_| {
                    Fail::new("a session id has to be text", "see `servo sessions`")
                })?);
            }
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Resume { id })
}

fn sessions_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut all = false;
    let mut json = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Long("all") => all = true,
            Long("json") => json = true,
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::Sessions)),
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Sessions { all, json })
}

fn plugins_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut json = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Long("json") => json = true,
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::Plugins)),
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Plugins { json })
}

fn inspect_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let Some(arg) = parser.next()? else {
        return Err(Fail::new(
            "`inspect` needs a subject",
            "the subjects are `--system-prompt` and `request`; see `servo inspect --help`",
        ));
    };
    match arg {
        Short('h') | Long("help") => Ok(Command::Help(HelpTopic::Inspect)),
        Long("system-prompt") => {
            let mut json = false;
            while let Some(arg) = parser.next()? {
                match arg {
                    Long("json") => json = true,
                    Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::Inspect)),
                    other => return Err(other.unexpected().into()),
                }
            }
            Ok(Command::Inspect(InspectArgs::SystemPrompt { json }))
        }
        Value(value) => {
            let subject = value
                .into_string()
                .map_err(|_| Fail::new("an inspect subject has to be text", "try `request`"))?;
            if subject != "request" {
                return Err(Fail::new(
                    format!("`inspect {subject}` is not a subject"),
                    "the subjects are `--system-prompt` and `request`",
                ));
            }
            let mut positionals = Vec::new();
            while let Some(arg) = parser.next()? {
                match arg {
                    Value(value) => positionals.push(value.into_string().map_err(|_| {
                        Fail::new("arguments have to be text", "see `servo inspect --help`")
                    })?),
                    Short('h') | Long("help") => {
                        return Ok(Command::Help(HelpTopic::InspectRequest));
                    }
                    other => return Err(other.unexpected().into()),
                }
            }
            let [session, seq] = <[String; 2]>::try_from(positionals).map_err(|_| {
                Fail::new(
                    "`inspect request` takes a session and a seq",
                    "both come from `servo sessions --json`",
                )
            })?;
            let seq = seq.parse().map_err(|_| {
                Fail::new(
                    format!("`{seq}` is not an event number"),
                    "it is the `seq` of a `model.request` event",
                )
            })?;
            Ok(Command::Inspect(InspectArgs::Request { session, seq }))
        }
        other => Err(other.unexpected().into()),
    }
}

fn cmd_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut args = Vec::new();
    while let Some(arg) = parser.next()? {
        match arg {
            Value(value) => {
                args.push(value.into_string().map_err(|_| {
                    Fail::new("arguments have to be text", "see `servo cmd --help`")
                })?)
            }
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::Cmd)),
            other => return Err(other.unexpected().into()),
        }
    }
    if args.is_empty() {
        return Err(Fail::new(
            "`cmd` needs a command name",
            "it runs an installed command as the model would",
        ));
    }
    Ok(Command::Cmd(args))
}

/// The help text for one command, written rather than generated.
///
/// Help is progressive disclosure: [`HelpTopic::Root`] is the index a model can
/// afford to read at any time, so it carries the command list and nothing else,
/// and a command's options are paid for only when its own `--help` is asked for.
/// Both are product surface, so every line is written out here and reviewed.
pub(crate) fn help(topic: HelpTopic) -> &'static str {
    match topic {
        HelpTopic::Root => ROOT_HELP,
        HelpTopic::Run => RUN_HELP,
        HelpTopic::Resume => RESUME_HELP,
        HelpTopic::Sessions => SESSIONS_HELP,
        HelpTopic::Plugins => PLUGINS_HELP,
        HelpTopic::Inspect => INSPECT_HELP,
        HelpTopic::InspectRequest => INSPECT_REQUEST_HELP,
        HelpTopic::Cmd => CMD_HELP,
    }
}

const ROOT_HELP: &str = "\
Usage: servo [command]

Commands:
  (none)              Start an interactive session in the terminal
  run <task|->        Run one task headlessly and exit
  resume [id]         Resume a session (default: the latest here)
  sessions            List sessions, newest first
  plugins             List plugins, their state, and contributions
  inspect <subject>   Show the system prompt, or re-encode a request
  cmd <name> [args…]  Run a command the way the model would
  help [command]      Show this text, or one command's

Run `servo <command> --help` for that command's arguments, options, and output.
";

const RUN_HELP: &str = "\
Usage: servo run <task|-> [options]

Run one task headlessly, then exit.

Arguments:
  <task>    What to do. `-` reads the task from stdin.

Options:
  --events jsonl      Write every event to stdout as JSON lines
  --no-stream         Ask for the whole reply instead of a stream
  -q, --quiet         Suppress progress lines on stderr
  -m, --model <spec>  Use `provider/model`, or `model` on the default provider

The answer goes on stdout and progress on stderr. Exits 0 when the turn
completed, 1 on a model or tool failure, 2 on a usage or config problem, and 3
when interrupted.
";

const RESUME_HELP: &str = "\
Usage: servo resume [id]

Resume a session in the terminal, keeping its transcript. Without an id, the
most recent session in this directory.
";

const SESSIONS_HELP: &str = "\
Usage: servo sessions [options]

List sessions, newest first. By default only those started in this directory.

Options:
  --all     List sessions from every directory
  --json    Print one JSON object per session
";

const PLUGINS_HELP: &str = "\
Usage: servo plugins [options]

List the plugins this build compiled in, whether each is enabled, and what each
contributes.

Options:
  --json    Print the list as JSON
";

const INSPECT_HELP: &str = "\
Usage: servo inspect <subject>

Subjects:
  --system-prompt [--json]  The rendered prompt, its tool schema, and the size of
                            each contribution
  request <session> <seq>   Re-encode a stored request and check its hash
";

const INSPECT_REQUEST_HELP: &str = "\
Usage: servo inspect request <session> <seq>

Re-encode one stored request and compare the bytes with the recorded hash.

Arguments:
  <session>    A session id, as `servo sessions` prints it
  <seq>        The `seq` of that session's `model.request` event
";

const CMD_HELP: &str = "\
Usage: servo cmd <name> [args…]

Run an installed command the way the model would, with no model in the loop.
";

/// `help [command]`, where the command names a [`HelpTopic`].
fn help_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut topic = HelpTopic::Root;
    while let Some(arg) = parser.next()? {
        let name = match arg {
            Value(value) => value
                .into_string()
                .map_err(|_| Fail::new("arguments have to be text", "see `servo --help`"))?,
            other => return Err(other.unexpected().into()),
        };
        topic = match (topic, name.as_str()) {
            (HelpTopic::Root, name) => named_topic(name).ok_or_else(|| {
                Fail::new(
                    format!("`{name}` is not a command"),
                    "the commands are listed by `servo --help`",
                )
            })?,
            (HelpTopic::Inspect, "request") => HelpTopic::InspectRequest,
            (_, other) => {
                return Err(Fail::new(
                    format!("`{other}` is not a subject of the command before it"),
                    "see `servo --help` for the commands that take a subject",
                ));
            }
        };
    }
    Ok(Command::Help(topic))
}

fn named_topic(name: &str) -> Option<HelpTopic> {
    Some(match name {
        "run" => HelpTopic::Run,
        "resume" => HelpTopic::Resume,
        "sessions" => HelpTopic::Sessions,
        "plugins" => HelpTopic::Plugins,
        "inspect" => HelpTopic::Inspect,
        "cmd" => HelpTopic::Cmd,
        "help" => HelpTopic::Root,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Command, Fail> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn no_arguments_is_the_interactive_session() {
        assert_eq!(parse_args(&[]).unwrap(), Command::Tui);
    }

    #[test]
    fn run_takes_a_task_and_its_flags_in_any_order() {
        let command = parse_args(&[
            "run",
            "--events",
            "jsonl",
            "-m",
            "local/llama",
            "-q",
            "do it",
        ])
        .unwrap();
        assert_eq!(
            command,
            Command::Run(RunArgs {
                task: Task::Text("do it".to_owned()),
                events_jsonl: true,
                no_stream: false,
                quiet: true,
                model: Some("local/llama".to_owned()),
            })
        );
    }

    #[test]
    fn a_dash_reads_the_task_from_stdin() {
        let command = parse_args(&["run", "-"]).unwrap();
        let Command::Run(args) = command else {
            panic!("expected run")
        };
        assert_eq!(args.task, Task::Stdin);
    }

    #[test]
    fn a_task_with_spaces_survives_as_one_argument() {
        let command = parse_args(&["run", "fix the tests"]).unwrap();
        let Command::Run(args) = command else {
            panic!("expected run")
        };
        assert_eq!(args.task, Task::Text("fix the tests".to_owned()));
    }

    #[test]
    fn a_second_task_is_a_usage_error() {
        let error = parse_args(&["run", "one", "two"]).unwrap_err();
        assert!(error.problem.contains("one task"), "{}", error.problem);
    }

    #[test]
    fn only_jsonl_is_an_events_format() {
        let error = parse_args(&["run", "--events", "xml", "x"]).unwrap_err();
        assert!(error.problem.contains("not a format"), "{}", error.problem);
        assert_eq!(error.hint, "the only format is `jsonl`");
    }

    #[test]
    fn an_unknown_command_points_at_the_help() {
        let error = parse_args(&["serve"]).unwrap_err();
        assert!(error.problem.contains("not a command"), "{}", error.problem);
        assert!(error.hint.contains("--help"));
    }

    #[test]
    fn an_unknown_flag_is_a_usage_error_with_the_two_line_hint() {
        let error = parse_args(&["run", "--bogus", "x"]).unwrap_err();
        assert!(error.problem.contains("--bogus"), "{}", error.problem);
        assert!(error.hint.contains("--help"));
    }

    #[test]
    fn inspect_wants_a_subject() {
        let error = parse_args(&["inspect"]).unwrap_err();
        assert!(
            error.problem.contains("needs a subject"),
            "{}",
            error.problem
        );
        assert_eq!(
            parse_args(&["inspect", "--system-prompt", "--json"]).unwrap(),
            Command::Inspect(InspectArgs::SystemPrompt { json: true })
        );
    }

    #[test]
    fn inspect_request_needs_a_session_and_a_number() {
        assert_eq!(
            parse_args(&["inspect", "request", "01ABC", "7"]).unwrap(),
            Command::Inspect(InspectArgs::Request {
                session: "01ABC".to_owned(),
                seq: 7
            })
        );
        let error = parse_args(&["inspect", "request", "01ABC"]).unwrap_err();
        assert!(
            error.problem.contains("takes a session"),
            "{}",
            error.problem
        );
        let error = parse_args(&["inspect", "request", "01ABC", "seven"]).unwrap_err();
        assert!(
            error.problem.contains("not an event number"),
            "{}",
            error.problem
        );
    }

    #[test]
    fn sessions_and_plugins_take_their_flags() {
        assert_eq!(
            parse_args(&["sessions", "--all", "--json"]).unwrap(),
            Command::Sessions {
                all: true,
                json: true
            }
        );
        assert_eq!(
            parse_args(&["plugins", "--json"]).unwrap(),
            Command::Plugins { json: true }
        );
    }

    #[test]
    fn help_is_reachable_bare_and_after_a_command() {
        assert_eq!(
            parse_args(&["--help"]).unwrap(),
            Command::Help(HelpTopic::Root)
        );
        assert_eq!(parse_args(&["-h"]).unwrap(), Command::Help(HelpTopic::Root));
        assert_eq!(
            parse_args(&["help"]).unwrap(),
            Command::Help(HelpTopic::Root)
        );
        assert_eq!(
            parse_args(&["run", "--help"]).unwrap(),
            Command::Help(HelpTopic::Run)
        );
        assert_eq!(
            parse_args(&["sessions", "--help"]).unwrap(),
            Command::Help(HelpTopic::Sessions)
        );
        assert_eq!(
            parse_args(&["inspect", "--system-prompt", "-h"]).unwrap(),
            Command::Help(HelpTopic::Inspect)
        );
        assert_eq!(
            parse_args(&["inspect", "request", "--help"]).unwrap(),
            Command::Help(HelpTopic::InspectRequest)
        );
        assert_eq!(
            parse_args(&["cmd", "--help"]).unwrap(),
            Command::Help(HelpTopic::Cmd)
        );
    }

    #[test]
    fn help_names_the_command_to_describe() {
        assert_eq!(
            parse_args(&["help", "run"]).unwrap(),
            Command::Help(HelpTopic::Run)
        );
        assert_eq!(
            parse_args(&["help", "inspect", "request"]).unwrap(),
            Command::Help(HelpTopic::InspectRequest)
        );
        let error = parse_args(&["help", "serve"]).unwrap_err();
        assert!(error.problem.contains("not a command"), "{}", error.problem);
        assert!(error.hint.contains("--help"));
        let error = parse_args(&["help", "run", "task"]).unwrap_err();
        assert!(error.problem.contains("not a subject"), "{}", error.problem);
    }

    #[test]
    fn the_index_carries_no_command_options() {
        let index = help(HelpTopic::Root);
        assert!(index.contains("Commands:"));
        for flag in ["--events", "--no-stream", "--quiet", "--model", "--json"] {
            assert!(!index.contains(flag), "root help mentions {flag}");
        }
        assert!(!index.contains("a small coding agent with one tool"));
    }

    #[test]
    fn a_command_help_lists_its_own_options_and_nothing_else() {
        let run = help(HelpTopic::Run);
        assert!(run.starts_with("Usage: servo run"));
        for flag in ["--events", "--no-stream", "--quiet", "--model"] {
            assert!(run.contains(flag), "run help is missing {flag}");
        }
        assert!(!run.contains("--all"), "run help borrowed a sessions flag");

        let sessions = help(HelpTopic::Sessions);
        assert!(sessions.starts_with("Usage: servo sessions"));
        assert!(sessions.contains("--all"));
        assert!(!sessions.contains("--events"));

        for topic in [
            HelpTopic::Root,
            HelpTopic::Run,
            HelpTopic::Resume,
            HelpTopic::Sessions,
            HelpTopic::Plugins,
            HelpTopic::Inspect,
            HelpTopic::InspectRequest,
            HelpTopic::Cmd,
        ] {
            let text = help(topic);
            assert!(text.starts_with("Usage: servo"), "{topic:?} has no usage");
            assert!(text.ends_with('\n'), "{topic:?} does not end in a newline");
        }
    }
}
