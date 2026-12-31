//! A definition file: YAML frontmatter that sets an agent up, and a body that tells
//! it how to work.
//!
//! Other tools write files of the same shape with other fields. What can be
//! translated is, and the rest is passed over.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use servo_agent_sdk::packages::{Package, PackageAgent};
use servo_agent_sdk::{ReasoningEffort, Sha256Hex, SpendLimits};
use sha2::{Digest, Sha256};

use crate::limits;

/// The longest `name`.
const NAME_MAX: usize = 64;

/// What other tools call `limits.requests`.
pub(crate) const TURN_LIMITS: [&str; 3] = ["maxTurns", "max_turns", "steps"];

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
    /// The skills it has read when it starts, in the order of the file.
    pub(crate) skills: Vec<String>,
    pub(crate) limits: SpendLimits,
    /// The hash of the file's text.
    pub(crate) sha256: Sha256Hex,
    pub(crate) path: PathBuf,
}

/// Read the definition `text`, which came from `path`.
///
/// The problem is a phrase that completes "this file is not a definition: ...".
pub(crate) fn parse(text: &str, path: &Path) -> Result<Definition, String> {
    read_as(text, path, None)
}

/// Read `agent` of the Agent Plugin `package`, whose name counts whatever the file says.
///
/// A skill that it names is that of its own package, when there is one.
pub(crate) fn parse_packaged(
    text: &str,
    path: &Path,
    agent: &PackageAgent,
    package: &Package,
) -> Result<Definition, String> {
    let mut definition = read_as(text, path, Some(agent))?;
    for skill in &mut definition.skills {
        let own = format!("{}:{skill}", package.name);
        if package.skills.iter().any(|skill| skill.name == own) {
            *skill = own;
        }
    }
    let instructions = definition.instructions.as_mut();
    if let Some(instructions) = instructions {
        *instructions = package.fill_in(instructions, None);
    }
    Ok(definition)
}

fn read_as(text: &str, path: &Path, agent: Option<&PackageAgent>) -> Result<Definition, String> {
    let (yaml, body) = split(text)?;
    let mut front = frontmatter(yaml)?;
    if agent.is_some_and(|agent| agent.for_copilot) {
        // It can be a list there, too.
        front.remove("model");
    }

    let written = text_field(&mut front, "name");
    let name = match agent {
        Some(agent) => agent.name.clone(),
        None => {
            let name = written?.unwrap_or_default();
            check_name(&name)?;
            name
        }
    };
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
    let worktree = flag(&mut front, "worktree")?.unwrap_or(isolated);
    if read_only && worktree {
        return Err("an agent cannot be read_only and have a worktree".to_owned());
    }
    let commands = front.remove("commands").map(globs).transpose()?;
    let skills = field(&mut front, "skills").map_or_else(|| Ok(Vec::new()), names)?;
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
        skills,
        limits,
        sha256: hash(text),
        path: path.to_path_buf(),
    })
}

/// The name a file that is no definition goes by. One that opens with frontmatter means
/// to be a definition, so where that cannot be read it is what its `name:` line says, or
/// else what the file at `path` is called.
pub(crate) fn name_of(text: &str, path: &Path) -> Option<String> {
    let read = split(text)
        .ok()
        .and_then(|(yaml, _)| frontmatter(yaml).ok());
    if let Some(mut front) = read {
        return text_field(&mut front, "name").ok()?;
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let named = lines
        .take_while(|line| line.trim_end() != "---")
        .find_map(|line| line.strip_prefix("name:"))
        .map(|name| name.trim().trim_matches(['"', '\'']))
        .filter(|name| !name.is_empty());
    let stem = || {
        let stem = path.file_stem()?.to_str()?;
        Some(stem.strip_suffix(".agent").unwrap_or(stem))
    };
    named.or_else(stem).map(str::to_owned)
}

pub(crate) fn hash(text: &str) -> Sha256Hex {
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

/// The `skills` names, as a list or as one text with commas, which are the two ways
/// other tools write them. One that is there twice is read once.
fn names(value: Value) -> Result<Vec<String>, String> {
    let problem = || "skills must be a list of skill names".to_owned();
    let written = match value {
        Value::String(text) => text.split(',').map(str::to_owned).collect(),
        Value::Array(entries) => entries
            .into_iter()
            .map(|entry| match entry {
                Value::String(name) => Ok(name),
                _ => Err(problem()),
            })
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err(problem()),
    };
    let mut names: Vec<String> = Vec::new();
    for name in written {
        let name = name.trim();
        if !name.is_empty() && !names.iter().any(|known| known == name) {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

/// The text between the opening `---` line and the next one, and what follows.
pub(crate) fn split(text: &str) -> Result<(&str, &str), String> {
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

pub(crate) fn frontmatter(yaml: &str) -> Result<Map<String, Value>, String> {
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
pub(crate) fn read(yaml: &str) -> Result<Map<String, Value>, String> {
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
