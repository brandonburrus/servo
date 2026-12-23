//! A definition file: YAML frontmatter that sets an agent up, and a body that tells
//! it how to work.
//!
//! Other tools write files of the same shape with other fields. What can be
//! translated is, and every field that is not used is kept by name, so a file whose
//! restrictions Servo does not apply is never taken for one whose are.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use servo_agent_sdk::{ReasoningEffort, Sha256Hex, SpendLimits};
use sha2::{Digest, Sha256};

use crate::limits;

/// The longest `name`.
const NAME_MAX: usize = 64;

/// What other tools call `limits.requests`.
const TURN_LIMITS: [&str; 3] = ["maxTurns", "max_turns", "steps"];

/// A kind of agent, as its file describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Definition {
    pub(crate) name: String,
    pub(crate) description: String,
    /// The body, when there is one.
    pub(crate) instructions: Option<String>,
    /// As written, so it may be a short name. Absent for the parent's model.
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<ReasoningEffort>,
    pub(crate) read_only: bool,
    pub(crate) worktree: bool,
    /// Globs of the commands it is offered. Absent for the parent's.
    pub(crate) commands: Option<Vec<String>>,
    pub(crate) limits: SpendLimits,
    /// The fields of the file that did nothing, sorted.
    pub(crate) unused: Vec<String>,
    /// The hash of the file's text.
    pub(crate) sha256: Sha256Hex,
    pub(crate) path: PathBuf,
}

/// Read the definition `text`, which came from `path`.
///
/// The problem is a phrase that completes "this definition was not loaded: ...".
pub(crate) fn parse(text: &str, path: &Path) -> Result<Definition, String> {
    let (yaml, body) = split(text)?;
    // Every field that is read is taken out, and what is left was not used.
    let mut front = frontmatter(yaml)?;

    let name = text_field(&mut front, "name")?.unwrap_or_default();
    check_name(&name)?;
    let description = text_field(&mut front, "description")?
        .filter(|description| !description.is_empty())
        .ok_or("description is missing or empty")?;
    let model =
        text_field(&mut front, "model")?.filter(|model| !model.is_empty() && model != "inherit");
    let effort = text_field(&mut front, "effort")?
        .map(|effort| ReasoningEffort::parse(effort).map_err(|error| error.message().to_owned()))
        .transpose()?;
    let read_only = flag(&mut front, "read_only")?.unwrap_or(false);
    let isolated = front.get("isolation").and_then(Value::as_str) == Some("worktree");
    if isolated {
        front.remove("isolation");
    }
    let worktree = flag(&mut front, "worktree")?.unwrap_or(isolated);
    if read_only && worktree {
        return Err("an agent cannot be read_only and have a worktree".to_owned());
    }
    let commands = front.remove("commands").map(globs).transpose()?;
    let mut limits = match field(&mut front, "limits") {
        Some(value) => limits::read("limits", &value)?,
        None => SpendLimits::default(),
    };
    for key in TURN_LIMITS {
        if let Some(value) = field(&mut front, key) {
            let turns = limits::count(key, &value)?;
            limits.requests.get_or_insert(turns);
        }
    }

    let body = body.trim();
    Ok(Definition {
        name,
        description,
        instructions: (!body.is_empty()).then(|| body.to_owned()),
        model,
        effort,
        read_only,
        worktree,
        commands,
        limits,
        unused: front.into_iter().map(|(key, _)| key).collect(),
        sha256: hash(text),
        path: path.to_path_buf(),
    })
}

fn hash(text: &str) -> Sha256Hex {
    let digest = Sha256::digest(text.as_bytes());
    Sha256Hex::new(
        digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
    )
}

fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("name is missing or empty".to_owned());
    }
    if name.len() > NAME_MAX {
        return Err(format!("name is longer than {NAME_MAX} characters"));
    }
    if !name
        .bytes()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_')
    {
        return Err("name may only use lowercase letters, digits, - and _".to_owned());
    }
    Ok(())
}

/// The value of `key`, where one that is null says nothing.
fn field(front: &mut Map<String, Value>, key: &str) -> Option<Value> {
    front.remove(key).filter(|value| !value.is_null())
}

/// A field that holds text, trimmed. A number or a boolean is the text it was
/// written as, so `name: 123` is the name `123`; a list or a mapping is an error.
fn text_field(front: &mut Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match field(front, key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.trim().to_owned())),
        Some(value @ (Value::Number(_) | Value::Bool(_))) => Ok(Some(value.to_string())),
        Some(_) => Err(format!("{key} must be text")),
    }
}

/// A field that is true or false. Anything else that is there, an empty value
/// included, is an error and not the default: `read_only: ture` that started an agent
/// which can write would be the worse mistake.
fn flag(front: &mut Map<String, Value>, key: &str) -> Result<Option<bool>, String> {
    match front.remove(key) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(value)),
        Some(_) => Err(format!("{key} must be true or false")),
    }
}

/// The `commands` patterns. They only ever choose from what the parent has, so one
/// that takes names away is refused rather than given a second meaning.
fn globs(value: Value) -> Result<Vec<String>, String> {
    let problem = || "commands must be a list of command names, where * stands for any text";
    let Value::Array(entries) = value else {
        return Err(problem().to_owned());
    };
    entries
        .into_iter()
        .map(|entry| match entry {
            Value::String(glob) if glob.starts_with('!') => Err(format!(
                "commands has {glob}, but a pattern cannot start with !; name the commands to offer"
            )),
            Value::String(glob) if !glob.trim().is_empty() => Ok(glob.trim().to_owned()),
            _ => Err(problem().to_owned()),
        })
        .collect()
}

/// The text between the opening `---` line and the next one, and what follows.
fn split(text: &str) -> Result<(&str, &str), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let opening = lines.next().unwrap_or_default();
    if opening.trim_end() != "---" {
        return Err("the file does not open with a --- frontmatter line".to_owned());
    }
    let start = opening.len();
    let mut offset = start;
    for line in lines {
        if line.trim_end() == "---" {
            return Ok((&text[start..offset], &text[offset + line.len()..]));
        }
        offset += line.len();
    }
    Err("the frontmatter is not closed by a --- line".to_owned())
}

fn frontmatter(yaml: &str) -> Result<Map<String, Value>, String> {
    read(yaml).or_else(|problem| {
        // An unquoted value with a colon in it is not YAML, and is how descriptions
        // are often written for more forgiving tools: "Use when: ...". Quoting the
        // two fields that are always text and trying once more loads such a file
        // without loosening anything else.
        requote(yaml)
            .and_then(|requoted| read(&requoted).ok())
            .ok_or_else(|| format!("the frontmatter is not valid YAML: {problem}"))
    })
}

/// The frontmatter as a mapping. Nothing at all is an empty one.
fn read(yaml: &str) -> Result<Map<String, Value>, String> {
    if yaml.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_saphyr::from_str::<Value>(yaml) {
        Ok(Value::Object(front)) => Ok(front),
        Ok(Value::Null) => Ok(Map::new()),
        Ok(_) => Err("it is not a mapping of fields".to_owned()),
        Err(error) => {
            let text = error.to_string();
            Err(text.lines().next().unwrap_or_default().trim().to_owned())
        }
    }
}

/// The frontmatter with each plain `name:` or `description:` value that YAML would
/// misread put in single quotes, or `None` when there is nothing to change.
fn requote(yaml: &str) -> Option<String> {
    let mut changed = false;
    let lines: Vec<String> = yaml
        .lines()
        .map(|line| {
            for key in ["name", "description"] {
                let Some(value) = line
                    .strip_prefix(key)
                    .and_then(|rest| rest.strip_prefix(':'))
                else {
                    continue;
                };
                let value = value.trim();
                let plain =
                    !value.is_empty() && !value.starts_with(|c: char| "\"'>|[{&*!%@#".contains(c));
                let ambiguous =
                    value.contains(": ") || value.contains(" #") || value.ends_with(':');
                if plain && ambiguous {
                    changed = true;
                    return format!("{key}: '{}'", value.replace('\'', "''"));
                }
            }
            line.to_owned()
        })
        .collect();
    changed.then(|| lines.join("\n"))
}

#[cfg(test)]
mod tests;
