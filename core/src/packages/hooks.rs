//! The hooks of a package: which of them Servo can ask, and what each runs.
//!
//! Servo has one tool, which runs a command line in `bash`. So whether a hook can ever fire
//! is known here, before the owner is asked about it, and one that cannot is named there.

use regex::Regex;
use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::packages::{PackageDialect, PackageEvent, PackageProgram};

use super::contents::Contents;
use super::standard;

pub(super) mod copilot;

/// The tool of Claude Code that Servo's one tool is for a hook.
const BASH: &str = "Bash";
/// The starts of a session that Servo has, by the names that Claude Code gives them.
const STARTS: [&str; 2] = ["startup", "resume"];
/// The longest that a hook may take, in seconds, which is what Claude Code gives most.
const LONGEST: u64 = 600;
/// What it gives a hook that a prompt waits for.
const FOR_A_PROMPT: u64 = 30;
/// What a hook of the standard gets, which has no field for it.
const FOR_THE_STANDARD: u64 = 60;

/// A program that is asked at one event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hook {
    pub event: PackageEvent,
    /// Whose rules its input and its answer follow.
    pub dialect: PackageDialect,
    /// With every placeholder as the package writes it.
    pub program: PackageProgram,
    /// What it sets for its program, where only folders of the package are to be filled in.
    pub env: Vec<(String, String)>,
    /// The folder of the package that it runs in, when it names one.
    pub folder: Option<String>,
    /// The starts of a session that it is asked at, when those are not all.
    pub starts: Vec<String>,
    /// The command lines that it is asked about, when those are not all.
    pub only: Option<String>,
    pub timeout_s: u64,
    /// Whether nothing waits for it.
    pub in_background: bool,
}

impl Hook {
    /// Everything that says what it runs and when.
    pub(super) fn definition(&self) -> Value {
        let program = match &self.program {
            PackageProgram::Direct { program, args } => json!({ "command": program, "args": args }),
            PackageProgram::Shell(line) => json!({ "shell": line }),
        };
        let mut definition = json!({
            "event": self.event.as_str(),
            "claude": self.dialect == PackageDialect::Claude,
            "program": program,
            "starts": self.starts,
            "only": self.only,
            "timeout": self.timeout_s,
            "background": self.in_background,
        });
        // What the other formats do not have is not in theirs, so that a hook of one is the
        // hook that was approved before Servo knew this one.
        if self.dialect.is_copilot() {
            definition["copilot"] = json!({
                "own_names": self.dialect == PackageDialect::Copilot,
                "env": self.env,
                "folder": self.folder,
            });
        }
        definition
    }
}

/// Why a hook is left out.
enum Refusal {
    /// It could run, and Servo has nothing that it is asked at.
    NeverFires(String),
    Other(String),
}

impl<T: Into<String>> From<T> for Refusal {
    fn from(why: T) -> Self {
        Self::Other(why.into())
    }
}

/// Add the hooks in `file`, which Claude Code writes with or without a `hooks` around them.
pub(super) fn add_claude(contents: &mut Contents, file: &Map<String, Value>) {
    let events = match file.get("hooks") {
        Some(Value::Object(events)) => events,
        _ => file,
    };
    for (event, groups) in events {
        if matches!(event.as_str(), "modules" | "description") {
            continue;
        }
        let groups = groups.as_array().map(Vec::as_slice).unwrap_or_default();
        if groups.is_empty() {
            continue;
        }
        let Some(known) = known(event, PackageEvent::ALL) else {
            contents.skip(
                format!("the {event} hooks"),
                "Servo does not have that event",
            );
            continue;
        };
        for group in groups {
            let matcher = group.get("matcher").and_then(Value::as_str);
            let matcher = matcher.unwrap_or_default();
            let what = match matcher {
                "" | "*" => format!("a {event} hook"),
                matcher => format!("the {event} hook for {matcher}"),
            };
            let handlers = group.get("hooks").and_then(Value::as_array);
            let Some(handlers) = handlers else {
                contents.skip(what, "it has no list of hooks in it");
                continue;
            };
            for handler in handlers {
                match claude(known, matcher, handler) {
                    Ok(hook) => {
                        if handler.get("onFailure").and_then(Value::as_str) == Some("block") {
                            contents.skip(
                                format!("onFailure of {what}"),
                                "a hook that fails lets things go on here",
                            );
                        }
                        contents.hooks.push(hook);
                    }
                    Err(Refusal::NeverFires(why)) => contents.skip_first(&what, &why),
                    Err(Refusal::Other(why)) => contents.skip(&*what, why),
                }
            }
        }
    }
}

fn known(event: &str, events: impl IntoIterator<Item = PackageEvent>) -> Option<PackageEvent> {
    events.into_iter().find(|known| known.as_str() == event)
}

fn is_about_a_tool(event: PackageEvent) -> bool {
    matches!(
        event,
        PackageEvent::PreToolUse | PackageEvent::PostToolUse | PackageEvent::PostToolUseFailure
    )
}

fn claude(event: PackageEvent, matcher: &str, handler: &Value) -> Result<Hook, Refusal> {
    let handler = handler.as_object().ok_or("it is not an object")?;
    let field = |key: &str| handler.get(key).and_then(Value::as_str);
    match field("type") {
        Some("command") => {}
        Some(kind) => return Err(format!("Servo does not have hooks of the type {kind}").into()),
        None => return Err("it has no type".into()),
    }
    let mut starts = Vec::new();
    if is_about_a_tool(event) {
        if !is_match(matcher, BASH)? {
            return Err(never_fires());
        }
    } else if event == PackageEvent::SessionStart {
        for start in STARTS {
            if is_match(matcher, start)? {
                starts.push(start.to_owned());
            }
        }
        if starts.is_empty() {
            return Err(Refusal::NeverFires(
                "Servo has no such start of a session, so it would never run".to_owned(),
            ));
        }
        if starts.len() == STARTS.len() {
            starts.clear();
        }
    }
    let only = match field("if") {
        None => None,
        Some(_) if !is_about_a_tool(event) => {
            return Err(Refusal::NeverFires(
                "it has an if, with which it never runs at this event".to_owned(),
            ));
        }
        Some(rule) => only(rule)?,
    };
    let command = field("command").filter(|command| !command.trim().is_empty());
    let command = command.ok_or("it has no command")?.to_owned();
    let program = match handler.get("args") {
        Some(_) => PackageProgram::Direct {
            program: command,
            args: standard::list(handler, "args")?,
        },
        None if field("shell").is_some_and(|shell| shell != "bash") => {
            return Err("Servo runs its line in bash alone".into());
        }
        None => PackageProgram::Shell(command),
    };
    let texts: Vec<&String> = match &program {
        PackageProgram::Direct { program, args } => [program].into_iter().chain(args).collect(),
        PackageProgram::Shell(line) => vec![line],
    };
    if texts.iter().any(|text| text.contains("${user_config.")) {
        return Err("it needs a setting that Servo does not ask for".into());
    }
    let longest = match event {
        PackageEvent::UserPromptSubmit => FOR_A_PROMPT,
        _ => LONGEST,
    };
    let timeout_s = match handler.get("timeout") {
        None => longest,
        Some(timeout) => seconds(timeout, LONGEST)?,
    };
    let is_set = |key: &str| handler.get(key) == Some(&Value::Bool(true));
    Ok(Hook {
        event,
        dialect: PackageDialect::Claude,
        program,
        env: Vec::new(),
        folder: None,
        starts,
        only,
        timeout_s,
        in_background: is_set("async") || is_set("asyncRewake"),
    })
}

/// `timeout` in whole seconds, and no more than `longest`.
fn seconds(timeout: &Value, longest: u64) -> Result<u64, String> {
    let seconds = timeout.as_f64().filter(|seconds| *seconds > 0.0);
    let seconds = seconds.ok_or("its timeout is not a number of seconds")?;
    // In range by the clamp, and whole by the rounding.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let seconds = seconds.ceil().clamp(1.0, longest as f64) as u64;
    Ok(seconds)
}

fn never_fires() -> Refusal {
    Refusal::NeverFires(
        "it is for tools that Servo does not have, so it would never run".to_owned(),
    )
}

/// Whether `matcher` has `value`: a list of names, or a regular expression when there is
/// anything in it that no name has.
fn is_match(matcher: &str, value: &str) -> Result<bool, String> {
    if matches!(matcher, "" | "*") {
        return Ok(true);
    }
    let in_a_name = |c: char| c.is_ascii_alphanumeric() || "_- ,|".contains(c);
    if matcher.chars().all(in_a_name) {
        return Ok(matcher.split(['|', ',']).any(|name| name.trim() == value));
    }
    Regex::new(matcher)
        .map(|matcher| matcher.is_match(value))
        .map_err(|_| "Servo cannot read its matcher, so it does not run it".to_owned())
}

/// The command lines that the `if` of a hook has, or `None` when it has them all.
fn only(rule: &str) -> Result<Option<String>, Refusal> {
    let (tool, lines) = match rule.trim().split_once('(') {
        Some((tool, rest)) => (
            tool,
            rest.strip_suffix(')').ok_or("Servo cannot read its if")?,
        ),
        None => (rule.trim(), "*"),
    };
    if tool != BASH {
        return Err(never_fires());
    }
    Ok((!matches!(lines.trim(), "" | "*")).then(|| lines.trim().to_owned()))
}

/// Add the hooks of the standard in `events`. `check` says what is wrong with a command.
pub(super) fn add_standard(
    contents: &mut Contents,
    events: &Map<String, Value>,
    check: &dyn Fn(&str) -> Result<(), String>,
) {
    let defined = || {
        let events = PackageEvent::ALL.into_iter();
        events.filter(|event| *event != PackageEvent::PostToolUseFailure)
    };
    for (event, handlers) in events {
        let what = format!("the {event} hooks");
        let Some(known) = known(event, defined()) else {
            contents.skip(what, "the format has no such event");
            continue;
        };
        let handlers = handlers.as_array().filter(|handlers| !handlers.is_empty());
        let Some(handlers) = handlers else {
            contents.skip(what, "they are not a list with hooks in it");
            continue;
        };
        for handler in handlers {
            match direct(handler, check) {
                Ok(program) => contents.hooks.push(Hook {
                    event: known,
                    dialect: PackageDialect::Standard,
                    program,
                    env: Vec::new(),
                    folder: None,
                    starts: match known {
                        // A session that goes on is not a new one there.
                        PackageEvent::SessionStart => vec!["startup".to_owned()],
                        _ => Vec::new(),
                    },
                    only: None,
                    timeout_s: FOR_THE_STANDARD,
                    in_background: false,
                }),
                Err(problem) => contents.skip(format!("a {event} hook"), problem),
            }
        }
    }
}

fn direct(
    handler: &Value,
    check: &dyn Fn(&str) -> Result<(), String>,
) -> Result<PackageProgram, String> {
    let handler = handler.as_object().ok_or("it is not an object")?;
    for (key, value) in handler {
        let extends = |value: &Value| {
            let spaces = value.as_object();
            spaces.is_some_and(|spaces| spaces.values().all(Value::is_object))
        };
        match key.as_str() {
            "command" | "args" => {}
            "extensions" if extends(value) => {}
            "extensions" => return Err("its extensions are not objects".to_owned()),
            key => return Err(format!("{key} is not a field of such a hook")),
        }
    }
    let command = handler.get("command").and_then(Value::as_str);
    let command = command.filter(|command| !command.is_empty());
    let command = command.ok_or("it has no command")?;
    check(command)?;
    Ok(PackageProgram::Direct {
        program: command.to_owned(),
        args: standard::list(handler, "args")?,
    })
}

#[cfg(test)]
mod tests;
