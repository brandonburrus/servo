//! The file of an automation: its settings on top, and the task below.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value};
use servo_agent_sdk::{PermissionMode, ReasoningEffort};

use crate::limits::Limits;
use crate::schedule::{Schedule, duration};

/// The longest name.
const NAME_MAX: usize = 64;

/// The longest file, so that the page that shows it whole can be read.
pub(crate) const FILE_MAX: usize = 64 * 1024;

/// The settings that are left when a file is read, which none of them may be.
const KNOWN: &str = "description, cwd, on, goes_to, worktree, on_ask, model, effort, agent, \
                     permissions, limits, missed, and tell";

/// What an automation is, as its file has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Automation {
    pub(crate) name: String,
    pub(crate) description: String,
    /// Whole, with the home folder in place of `~`.
    pub(crate) cwd: PathBuf,
    pub(crate) on: Vec<Schedule>,
    pub(crate) worktree: bool,
    pub(crate) on_ask: Asking,
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<ReasoningEffort>,
    pub(crate) agent: Option<String>,
    /// Absent for the owner's mode.
    pub(crate) permissions: Option<PermissionMode>,
    pub(crate) limits: Limits,
    pub(crate) missed: Missed,
    pub(crate) tell: Tell,
    pub(crate) task: String,
    /// The settings that the file has, by name.
    pub(crate) written: Vec<String>,
}

/// What becomes of a question that a run asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Asking {
    Wait,
    Refuse,
    /// It waits this long, and is then refused.
    After(Duration),
}

/// What becomes of the times at which the machine was off or asleep.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Missed {
    #[default]
    Once,
    Skip,
}

/// Which ends of a run the owner is told of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tell {
    Always,
    #[default]
    Problems,
    Never,
}

impl Automation {
    /// Read the automation `name` from the `text` of its file, for an owner whose home
    /// folder is `home`.
    pub(crate) fn parse(name: &str, text: &str, home: Option<&Path>) -> Result<Self, String> {
        check_name(name)?;
        if text.len() > FILE_MAX {
            return Err(format!("the file is larger than {} KiB", FILE_MAX / 1024));
        }
        let (yaml, task) = split(text)?;
        let mut front = settings(yaml)?;
        let written = front.keys().cloned().collect();

        let description = text_of(&mut front, "description")?.ok_or("description is missing")?;
        if description.lines().count() > 1 {
            return Err("description must be one line".to_owned());
        }
        let cwd = text_of(&mut front, "cwd")?.ok_or("cwd is missing")?;
        let cwd = folder(&cwd, home)?;
        let on = triggers(front.remove("on"))?;
        match text_of(&mut front, "goes_to")?.as_deref() {
            None | Some("new") => {}
            Some(other @ ("continue" | "dispatch")) => return Err(unavailable("goes_to", other)),
            Some(other) => return Err(format!("goes_to is {other}, and must be new")),
        }
        let worktree = match front.remove("worktree") {
            None => false,
            Some(Value::Bool(worktree)) => worktree,
            Some(other) => return Err(format!("worktree is {other}, and must be true or false")),
        };
        let on_ask = match text_of(&mut front, "on_ask")?.as_deref() {
            None => Asking::After(Duration::from_secs(24 * 60 * 60)),
            Some("wait") => Asking::Wait,
            Some("refuse") => Asking::Refuse,
            Some(text) => Asking::After(duration(text).ok_or_else(|| {
                format!("on_ask is {text}, and must be wait, refuse, or a time such as 24h")
            })?),
        };
        let effort = text_of(&mut front, "effort")?
            .map(|effort| ReasoningEffort::parse(effort).map_err(|e| e.message().to_owned()))
            .transpose()?;
        let permissions = match text_of(&mut front, "permissions")?.as_deref() {
            None => None,
            Some("auto") => return Err(unavailable("permissions", "auto")),
            Some(mode) => Some(
                PermissionMode::parse(mode)
                    .ok_or_else(|| format!("permissions is {mode}, and must be all or manual"))?,
            ),
        };
        let limits = match front.remove("limits") {
            Some(limits) => Limits::read(&limits)?,
            None => Limits::default(),
        };
        let missed = match text_of(&mut front, "missed")?.as_deref() {
            None | Some("once") => Missed::Once,
            Some("skip") => Missed::Skip,
            Some(other) => return Err(format!("missed is {other}, and must be once or skip")),
        };
        let tell = match text_of(&mut front, "tell")?.as_deref() {
            None | Some("problems") => Tell::Problems,
            Some("always") => Tell::Always,
            Some("never") => Tell::Never,
            Some(other) => {
                return Err(format!(
                    "tell is {other}, and must be always, problems, or never"
                ));
            }
        };
        let (model, agent) = (text_of(&mut front, "model")?, text_of(&mut front, "agent")?);
        if let Some(key) = front.keys().next() {
            return Err(format!("{key} is not a setting; the settings are {KNOWN}"));
        }
        let task = task.trim();
        if task.is_empty() {
            return Err("the task is missing; write it below the settings".to_owned());
        }
        Ok(Self {
            name: name.to_owned(),
            description,
            cwd,
            on,
            worktree,
            on_ask,
            model,
            effort,
            agent,
            permissions,
            limits,
            missed,
            tell,
            task: task.to_owned(),
            written,
        })
    }
}

/// Whether `name` can name an automation, and so a file.
pub(crate) fn check_name(name: &str) -> Result<(), String> {
    let allowed = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_';
    if name.is_empty() || name.len() > NAME_MAX || !name.bytes().all(allowed) {
        return Err(format!(
            "an automation's name has 1 to {NAME_MAX} lowercase letters, digits, - and _"
        ));
    }
    if name.starts_with('-') {
        return Err("an automation's name cannot start with -".to_owned());
    }
    Ok(())
}

fn unavailable(key: &str, value: &str) -> String {
    format!("{key}: {value} does not work in this version of Servo")
}

/// What starts it.
fn triggers(on: Option<Value>) -> Result<Vec<Schedule>, String> {
    const EXAMPLE: &str = "such as `- cron: \"0 9 * * 1-5\"`, `- every: 2h`, or \
                           `- once: 2027-01-04T09:00`";
    let Some(Value::Array(entries)) = on.filter(|on| *on != Value::Array(Vec::new())) else {
        return Err(format!("on must be a list of what starts it, {EXAMPLE}"));
    };
    let read = entries.into_iter().map(|entry| {
        let mut entry = match entry {
            Value::Object(entry) if entry.len() == 1 => entry.into_iter(),
            _ => return Err(format!("each entry of on has one key, {EXAMPLE}")),
        };
        let (key, value) = entry.next().unwrap_or_default();
        match (key.as_str(), &value) {
            ("cron", Value::String(line)) => Schedule::cron(line),
            ("every", Value::String(every)) => Schedule::every(every),
            ("once", Value::String(at)) => Schedule::once(at),
            ("cron" | "every" | "once", other) => {
                Err(format!("{key} is {other}, and must be text, {EXAMPLE}"))
            }
            ("check" | "github" | "git" | "files" | "session", _) => {
                Err(format!("on: {key} does not work in this version of Servo"))
            }
            _ => Err(format!("on: {key} starts nothing; use one {EXAMPLE}")),
        }
    });
    read.collect()
}

/// The folder that `written` names.
fn folder(written: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    let path = match written.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            let home = home.ok_or("cwd starts with ~, and the home folder is not known")?;
            home.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(written),
    };
    let plain = |part: Component<'_>| !matches!(part, Component::ParentDir | Component::CurDir);
    if !path.is_absolute() || !path.components().all(plain) {
        return Err(format!(
            "cwd is {written}, and must be a whole path, such as ~/project"
        ));
    }
    Ok(path)
}

/// A setting that is text, which may not be empty when it is there.
fn text_of(front: &mut Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match front.remove(key) {
        None => Ok(None),
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(Some(text.trim().to_owned())),
        Some(_) => Err(format!("{key} must be text")),
    }
}

/// The text between the opening `---` line and the next one, and what follows.
fn split(text: &str) -> Result<(&str, &str), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let opening = lines.next().unwrap_or_default();
    if opening.trim_end() != "---" {
        return Err("the file must begin with a --- line, then the settings".to_owned());
    }
    let mut offset = opening.len();
    for line in lines {
        if line.trim_end() == "---" {
            return Ok((&text[opening.len()..offset], &text[offset + line.len()..]));
        }
        offset += line.len();
    }
    Err("the settings must end with a --- line".to_owned())
}

fn settings(yaml: &str) -> Result<Map<String, Value>, String> {
    match serde_saphyr::from_str::<Value>(yaml) {
        Ok(Value::Object(front)) => Ok(front),
        Ok(_) => Err("the settings must be lines such as `cwd: ~/project`".to_owned()),
        Err(error) => {
            let error = error.to_string();
            let first = error.lines().next().unwrap_or_default().trim();
            Err(format!("the settings are not valid YAML: {first}"))
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
