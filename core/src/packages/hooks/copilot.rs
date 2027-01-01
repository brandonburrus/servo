//! The hooks that a package has for GitHub Copilot.
//!
//! An event has two names there, and the one that a file uses chooses how a hook is told what
//! happened, and what its matcher is compared with.

use regex::Regex;
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::packages::{
    PackageDialect, PackageEvent, PackageProgram, placeholders,
};

use super::super::contents::{Contents, Format};
use super::super::{files, standard};
use super::{BASH, Hook, LONGEST, Refusal, is_about_a_tool, known, never_fires, seconds};

/// What Copilot calls Servo's one tool in a file of its own names.
const NATIVE_BASH: &str = "bash";
/// What a hook gets that does not say, in seconds.
const TIMEOUT: u64 = 30;
/// The fields that hold a line for a shell on this system, the first that is there.
const LINES: [&str; 3] = [
    if cfg!(target_os = "macos") {
        "osx"
    } else {
        "linux"
    },
    "bash",
    "command",
];
/// The lines for a system that is not this one.
const LINES_ELSEWHERE: [&str; 4] = ["powershell", "windows", "osx", "linux"];

/// Add the hooks in `file`.
pub(in super::super) fn add(contents: &mut Contents, file: &Map<String, Value>) {
    if file.get("disableAllHooks") == Some(&Value::Bool(true)) {
        contents.skip("the hooks", "their file turns them off");
        return;
    }
    if let Some(version) = file.get("version").filter(|version| **version != 1) {
        contents.skip_first(
            "the hooks",
            &format!("Servo does not know version {version} of their file"),
        );
        return;
    }
    let events = match file.get("hooks") {
        Some(Value::Object(events)) => events,
        _ => return,
    };
    for (event, entries) in events {
        let entries = entries.as_array().map(Vec::as_slice).unwrap_or_default();
        if entries.is_empty() {
            continue;
        }
        let Some((known, dialect)) = event_of(event) else {
            contents.skip(
                format!("the {event} hooks"),
                "Servo does not have that event",
            );
            continue;
        };
        for entry in entries {
            let matcher = entry.get("matcher").and_then(Value::as_str);
            let matcher = matcher.unwrap_or_default();
            // Some files group their hooks below a matcher, as Claude Code's do.
            let handlers = match entry.get("hooks").and_then(Value::as_array) {
                Some(handlers) => handlers.iter().collect(),
                None => vec![entry],
            };
            let what = match matcher {
                "" | "*" => format!("a {event} hook"),
                matcher => format!("the {event} hook for {matcher}"),
            };
            for handler in handlers {
                match read(known, dialect, matcher, handler) {
                    Ok(hook) => contents.hooks.push(hook),
                    Err(Refusal::NeverFires(why)) => contents.skip_first(&what, &why),
                    Err(Refusal::Other(why)) => contents.skip(&*what, why),
                }
            }
        }
    }
}

/// The event that `name` is, and how a hook that is written with that name is told of it.
fn event_of(name: &str) -> Option<(PackageEvent, PackageDialect)> {
    let own = match name {
        "sessionStart" => PackageEvent::SessionStart,
        "userPromptSubmitted" => PackageEvent::UserPromptSubmit,
        "preToolUse" => PackageEvent::PreToolUse,
        "postToolUse" => PackageEvent::PostToolUse,
        "postToolUseFailure" => PackageEvent::PostToolUseFailure,
        "agentStop" => PackageEvent::Stop,
        name => {
            let event = known(name, PackageEvent::ALL)?;
            return Some((event, PackageDialect::CopilotCompatible));
        }
    };
    Some((own, PackageDialect::Copilot))
}

fn read(
    event: PackageEvent,
    dialect: PackageDialect,
    matcher: &str,
    handler: &Value,
) -> Result<Hook, Refusal> {
    let handler = handler.as_object().ok_or("it is not an object")?;
    let field = |key: &str| {
        let text = handler.get(key).and_then(Value::as_str);
        text.filter(|text| !text.trim().is_empty())
    };
    if let Some(kind) = field("type").filter(|kind| *kind != "command") {
        return Err(format!("Servo does not have hooks of the type {kind}").into());
    }
    if is_about_a_tool(event) && !is_match(dialect, matcher)? {
        return Err(never_fires());
    }
    let line = LINES.iter().find_map(|key| field(key));
    let program = match (field("exec"), line) {
        (Some(_), Some(_)) => return Err("it has both an exec and a line for a shell".into()),
        (Some(program), None) => PackageProgram::Direct {
            program: program.to_owned(),
            args: standard::list(handler, "args")?,
        },
        (None, Some(line)) => PackageProgram::Shell(line.to_owned()),
        (None, None) if LINES_ELSEWHERE.iter().any(|key| field(key).is_some()) => {
            return Err("it is only for another system".into());
        }
        (None, None) => return Err("it has no command".into()),
    };
    let timeout = handler.get("timeoutSec").or_else(|| handler.get("timeout"));
    Ok(Hook {
        event,
        dialect,
        program,
        env: env(handler)?,
        folder: field("cwd").map(folder).transpose()?,
        starts: Vec::new(),
        only: None,
        timeout_s: timeout.map_or(Ok(TIMEOUT), |timeout| seconds(timeout, LONGEST))?,
        in_background: false,
    })
}

/// Whether `matcher` has Servo's one tool. Copilot compares all of a name.
fn is_match(dialect: PackageDialect, matcher: &str) -> Result<bool, String> {
    if matches!(matcher, "" | "*" | "**") {
        return Ok(true);
    }
    let names: &[&str] = match dialect {
        PackageDialect::Copilot => &[NATIVE_BASH],
        // By either name, as a guard that is asked too often still guards.
        _ => &[BASH, NATIVE_BASH],
    };
    Regex::new(&format!("^(?:{matcher})$"))
        .map(|matcher| names.iter().any(|name| matcher.is_match(name)))
        .map_err(|_| "Servo cannot read its matcher, so it does not run it".to_owned())
}

/// The variables that `handler` sets. One that needs a value of the owner's is refused: what
/// a hook would get is not asked about, and it must not start without.
fn env(handler: &Map<String, Value>) -> Result<Vec<(String, String)>, String> {
    let Some(set) = handler.get("env").filter(|set| !set.is_null()) else {
        return Ok(Vec::new());
    };
    let set = set.as_object().ok_or("its env is not an object")?;
    set.iter()
        .map(|(name, value)| {
            let value = value
                .as_str()
                .ok_or("its env has a value that is no text")?;
            if needs_more(value) {
                return Err(format!(
                    "its {name} needs a variable that Servo does not ask for"
                ));
            }
            Ok((name.clone(), value.to_owned()))
        })
        .collect()
}

/// Whether something in `value` would be filled in that is not a folder of the package.
fn needs_more(value: &str) -> bool {
    let own = Format::Copilot.own_variables();
    let mut at = 0;
    for found in placeholders(value) {
        if !own.contains(&found.name) || value[at..found.from].contains('$') {
            return true;
        }
        at = found.to;
    }
    value[at..].contains('$')
}

/// The folder of the package that `cwd` is.
fn folder(cwd: &str) -> Result<String, String> {
    let own = placeholders(cwd).into_iter().next();
    let inside = match own {
        Some(own) if own.from == 0 && own.name.ends_with("PLUGIN_ROOT") => {
            cwd[own.to..].trim_start_matches('/')
        }
        _ => cwd,
    };
    let inside = if inside.is_empty() { "." } else { inside };
    if inside.contains('$') {
        return Err("it starts outside the plugin".to_owned());
    }
    files::path_named(inside).map_err(|_| "it starts outside the plugin".to_owned())
}

#[cfg(test)]
mod tests;
