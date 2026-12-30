//! The file of an automation: its settings on top, and the task below.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value};
use servo_agent_sdk::{PermissionMode, ReasoningEffort, SessionId};

use crate::check::Check;
use crate::limits::Limits;
use crate::schedule::{Schedule, duration};

mod flow;

pub(crate) use flow::Flow;

/// The longest name.
const NAME_MAX: usize = 64;

/// The longest file, so that the page that shows it whole can be read.
pub(crate) const FILE_MAX: usize = 64 * 1024;

/// The settings that are left when a file is read, which none of them may be.
const KNOWN: &str = "description, cwd, on, goes_to, session, worktree, on_ask, model, effort, agent, \
                     permissions, limits, missed, tell, workflow, and inputs";

/// What an automation is, as its file has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Automation {
    pub(crate) name: String,
    pub(crate) description: String,
    /// Whole, with the home folder in place of `~`.
    pub(crate) cwd: PathBuf,
    /// The times at which it starts.
    pub(crate) on: Vec<Schedule>,
    /// What else starts it. It has one of the two at least.
    pub(crate) checks: Vec<Check>,
    pub(crate) goes_to: GoesTo,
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
    /// What a run starts in place of the task, which is empty then.
    pub(crate) workflow: Option<Flow>,
    pub(crate) task: String,
    /// The settings that the file has, by name.
    pub(crate) written: Vec<String>,
}

/// Which session a run has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum GoesTo {
    /// One of its own.
    #[default]
    New,
    /// The one that the first run made.
    Continue,
    /// This one of the owner's.
    Session(SessionId),
    /// One that a model picks for each item.
    Dispatch,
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
        let (on, checks) = triggers(front.remove("on"), home)?;
        let goes_to = goes_to(&mut front)?;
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
            Some(mode) => Some(PermissionMode::parse(mode).ok_or_else(|| {
                format!("permissions is {mode}, and must be all, auto, or manual")
            })?),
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
        let workflow = Flow::read(&mut front, !checks.is_empty())?;
        if let Some(key) = front.keys().next() {
            return Err(format!("{key} is not a setting; the settings are {KNOWN}"));
        }
        let task = task.trim();
        match &workflow {
            None if task.is_empty() => {
                return Err("the task is missing; write it below the settings".to_owned());
            }
            Some(_) if !task.is_empty() => {
                return Err(
                    "there is a text below the settings, and the workflow is all that a \
                            run gets; give it what it needs under inputs"
                        .to_owned(),
                );
            }
            Some(_) if goes_to != GoesTo::New => {
                return Err(
                    "a workflow starts in a session of its own, so goes_to can only be \
                            new"
                    .to_owned(),
                );
            }
            _ => {}
        }
        Ok(Self {
            name: name.to_owned(),
            description,
            cwd,
            on,
            checks,
            goes_to,
            worktree,
            on_ask,
            model,
            effort,
            agent,
            permissions,
            limits,
            missed,
            tell,
            workflow,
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

/// Where its runs go. A session that is there already has its own settings.
fn goes_to(front: &mut Map<String, Value>) -> Result<GoesTo, String> {
    let named = text_of(front, "session")?;
    let to = match text_of(front, "goes_to")?.as_deref() {
        None | Some("new") => GoesTo::New,
        Some("continue") => match &named {
            Some(session) => GoesTo::Session(session_id(session)?),
            None => GoesTo::Continue,
        },
        Some("dispatch") => GoesTo::Dispatch,
        Some(other) => {
            return Err(format!(
                "goes_to is {other}, and must be new, continue, or dispatch"
            ));
        }
    };
    if !matches!(to, GoesTo::Session(_)) {
        return match named {
            Some(_) => Err("session is only for goes_to: continue".to_owned()),
            None => Ok(to),
        };
    }
    let own = ["worktree", "model", "effort", "agent"];
    match own.iter().find(|key| front.contains_key(**key)) {
        Some(key) => Err(format!("{key} is what the named session has already")),
        None => Ok(to),
    }
}

/// The session that `written` names, by its whole ID.
fn session_id(written: &str) -> Result<SessionId, String> {
    let plain = |c: u8| c.is_ascii_alphanumeric() || c == b'-' || c == b'_';
    match written.len() <= NAME_MAX && written.bytes().all(plain) {
        true => Ok(SessionId::new(written)),
        false => Err(format!("session is {written}, which is not a session's ID")),
    }
}

/// What starts it.
fn triggers(on: Option<Value>, home: Option<&Path>) -> Result<(Vec<Schedule>, Vec<Check>), String> {
    const EXAMPLE: &str = "such as `- cron: \"0 9 * * 1-5\"`, `- every: 2h`, \
                           `- once: 2027-01-04T09:00`, or `- git: { branch: main }`";
    let Some(Value::Array(entries)) = on.filter(|on| *on != Value::Array(Vec::new())) else {
        return Err(format!("on must be a list of what starts it, {EXAMPLE}"));
    };
    let (mut times, mut checks) = (Vec::new(), Vec::new());
    for entry in entries {
        let Value::Object(entry) = entry else {
            return Err(format!("each entry of on has one key, {EXAMPLE}"));
        };
        let (key, value, rest) = first(entry).ok_or_else(|| {
            format!("each entry of on has one key that says what starts it, {EXAMPLE}")
        })?;
        if let Some(check) = Check::read(&key, value.clone(), rest.clone(), home) {
            let check = check?;
            let file = check.script().map(|script| &script.file);
            let mut others = checks.iter().filter_map(Check::script);
            if let Some(file) = file.filter(|file| others.any(|other| other.file == **file)) {
                return Err(format!("on: check: {file} is there twice"));
            }
            checks.push(check);
            continue;
        }
        if let Some(beside) = rest.keys().next() {
            return Err(format!("on: {key} stands alone, without {beside}"));
        }
        times.push(match (key.as_str(), &value) {
            ("cron", Value::String(line)) => Schedule::cron(line)?,
            ("every", Value::String(every)) => Schedule::every(every)?,
            ("once", Value::String(at)) => Schedule::once(at)?,
            ("cron" | "every" | "once", other) => {
                return Err(format!("{key} is {other}, and must be text, {EXAMPLE}"));
            }
            _ => return Err(format!("on: {key} starts nothing; use one {EXAMPLE}")),
        });
    }
    Ok((times, checks))
}

/// The key of an entry that says what starts it, with its value, and what stands beside it.
fn first(mut entry: Map<String, Value>) -> Option<(String, Value, Map<String, Value>)> {
    const KINDS: [&str; 7] = ["cron", "once", "check", "github", "git", "files", "session"];
    let known = KINDS.iter().find(|kind| entry.contains_key(**kind));
    // Beside what is asked, `every` is how often. By itself it is a time.
    let key = match known {
        Some(kind) => (*kind).to_owned(),
        None if entry.contains_key("every") => "every".to_owned(),
        None => entry.keys().next()?.clone(),
    };
    let value = entry.remove(&key)?;
    Some((key, value, entry))
}

/// The folder that `written` names.
pub(crate) fn folder(written: &str, home: Option<&Path>) -> Result<PathBuf, String> {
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
