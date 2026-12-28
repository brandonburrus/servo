//! Definitions for an app, which lists them and changes them for the owner.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use servo_agent_sdk::protocol::rpc::{AgentText, DefinedAgent, DefinedAgents, WriteAgent};
use servo_agent_sdk::{ConfigScope, PluginConfig, Result, Sha256Hex, SpendLimits, Warning};

use crate::catalog;
use crate::definition::{self, Definition, TURN_LIMITS};
use crate::start::Agents;

/// The fields that an app changes. A file can say more.
const FIELDS: [&str; 7] = [
    "name",
    "description",
    "model",
    "effort",
    "read_only",
    "worktree",
    "limits",
];

/// Every definition that a session with `config` can start an agent from. Those directly in
/// one of `editable` can be changed.
///
/// # Errors
///
/// Settings that cannot be read.
pub fn defined(config: &PluginConfig, editable: &[PathBuf]) -> Result<DefinedAgents> {
    let agents = Agents::load(config)?;
    let dirs = &agents.settings.dirs;
    let rows = agents.catalog.definitions.iter();
    let rows = rows.map(|definition| row(definition, &dirs.project, editable));
    let skipped = agents.catalog.skipped.iter().map(|skipped| {
        Warning::new(
            format!(
                "{} was not read: {}",
                skipped.path.display(),
                skipped.problem
            ),
            "check the file and its permissions",
        )
    });
    Ok(DefinedAgents::new(rows.collect(), skipped.collect()))
}

/// The definition at `path`, when [`defined`] lists it.
///
/// # Errors
///
/// Settings that cannot be read.
pub fn defined_at(
    config: &PluginConfig,
    editable: &[PathBuf],
    path: &Path,
) -> Result<Option<AgentText>> {
    let agents = Agents::load(config)?;
    let mut found = agents.catalog.definitions.iter();
    let found = found.find(|definition| definition.path == path);
    Ok(found.map(|definition| {
        let instructions = definition.instructions.clone().unwrap_or_default();
        let row = row(definition, &agents.settings.dirs.project, editable);
        AgentText::new(row, instructions, definition.sha256.clone())
    }))
}

fn row(definition: &Definition, project: &[PathBuf], editable: &[PathBuf]) -> DefinedAgent {
    let dir = definition.path.parent().unwrap_or(Path::new(""));
    let scope = match project.iter().any(|known| known == dir) {
        true => ConfigScope::Project,
        false => ConfigScope::User,
    };
    let path = definition.path.clone();
    DefinedAgent::new(&definition.name, &definition.description, path, scope)
        .with_model(definition.model.clone())
        .with_effort(definition.effort.clone())
        .with_read_only(definition.read_only)
        .with_worktree(definition.worktree)
        .with_limits(definition.limits)
        .with_editable(editable.iter().any(|known| known == dir) && !definition.path.is_symlink())
}

/// The file directly in `dir` that calls itself `name`, with its text, or else where one
/// goes. One that is broken has its name too.
///
/// # Errors
///
/// A file that cannot be read.
pub fn file_of(dir: &Path, name: &str) -> std::io::Result<(PathBuf, Option<String>)> {
    for path in catalog::files(dir, &mut Vec::new()) {
        if let Ok((_, text)) = catalog::open(&path, None)
            && definition::name_of(&text).as_deref() == Some(name)
        {
            return Ok((path, Some(text)));
        }
    }
    let path = dir.join(format!("{name}.md"));
    match fs::read_to_string(&path) {
        Ok(text) => Ok((path, Some(text))),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok((path, None)),
        Err(error) => Err(error),
    }
}

/// The hash that a definition with this text has.
#[must_use]
pub fn hash_of(text: &str) -> Sha256Hex {
    definition::hash(text)
}

/// The file that says what `asked` does, made from `old`, whose other fields, comments, and
/// order stay.
///
/// # Errors
///
/// What a definition cannot say, or an `old` that is written in a way that does not let one
/// field be changed by itself. Each completes "the agent was not written: ...".
pub fn written(old: Option<&str>, asked: &WriteAgent) -> std::result::Result<String, String> {
    let text = match old {
        Some(old) => changed(old, asked)?,
        None => changed("---\nname:\ndescription:\n---\n", asked)?,
    };
    // Read again rather than trusted to be right: a field that is not where it seems to be
    // must not change what an agent may do.
    let is = definition::parse(&text, Path::new(""))?;
    let holds = is.name == asked.name
        && is.description == asked.description.trim()
        && is.instructions.as_deref().unwrap_or_default() == asked.instructions.trim()
        && is.model.as_deref() == model(asked)
        && is.effort == asked.effort
        && is.read_only == asked.read_only
        && is.worktree == asked.worktree
        && is.limits == asked.limits;
    let kept = old.is_none_or(|old| others(old) == others(&text));
    match holds && kept {
        true => Ok(text),
        false => Err("its file is written in a way that only an editor can change".to_owned()),
    }
}

/// The model that is asked for, where an empty one is none.
fn model(asked: &WriteAgent) -> Option<&str> {
    let model = asked.model.as_deref().map(str::trim);
    model.filter(|model| !model.is_empty() && *model != "inherit")
}

/// What a file says that an app does not change.
fn others(text: &str) -> Option<Map<String, Value>> {
    let (yaml, _) = definition::split(text).ok()?;
    let mut front = definition::frontmatter(yaml).ok()?;
    front.retain(|key, _| !FIELDS.contains(&key.as_str()) && !TURN_LIMITS.contains(&key.as_str()));
    Some(front)
}

fn changed(old: &str, asked: &WriteAgent) -> std::result::Result<String, String> {
    let (yaml, body) = definition::split(old)?;
    let was = definition::parse(old, Path::new("")).ok();
    let was = was.as_ref();
    let mut yaml = yaml.to_owned();
    let description = asked.description.trim();
    if was.is_none_or(|was| was.name != asked.name) {
        put(&mut yaml, "name", Some(&scalar(&asked.name)));
    }
    if was.is_none_or(|was| was.description != description) {
        put(&mut yaml, "description", Some(&scalar(description)));
    }
    if was.and_then(|was| was.model.as_deref()) != model(asked) {
        put(&mut yaml, "model", model(asked).map(scalar).as_deref());
    }
    let effort = asked.effort.as_ref();
    if was.and_then(|was| was.effort.as_ref()) != effort {
        let effort = effort.map(|effort| scalar(effort.as_str()));
        put(&mut yaml, "effort", effort.as_deref());
    }
    // `isolation` can say that it has a worktree, so not having one is said too.
    for (key, was, is) in [
        (
            "read_only",
            was.is_some_and(|was| was.read_only),
            asked.read_only,
        ),
        (
            "worktree",
            was.is_some_and(|was| was.worktree),
            asked.worktree,
        ),
    ] {
        if was != is {
            put(&mut yaml, key, Some(if is { "true" } else { "false" }));
        }
    }
    if was.map_or(SpendLimits::default(), |was| was.limits) != asked.limits {
        for key in TURN_LIMITS {
            put(&mut yaml, key, None);
        }
        put(&mut yaml, "limits", limits(&asked.limits).as_deref());
    }
    let instructions = asked.instructions.trim();
    let body = match body.trim() == instructions {
        true => body.to_owned(),
        false => format!("\n{instructions}\n"),
    };
    let opening = &old[..old.find('\n').map_or(old.len(), |end| end + 1)];
    Ok(format!("{opening}{yaml}---\n{body}"))
}

fn limits(limits: &SpendLimits) -> Option<String> {
    let dollars = limits.cost_micros.map(|micros| {
        let text = format!("{}.{:06}", micros / 1_000_000, micros % 1_000_000);
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    });
    let entries = [
        ("requests", limits.requests.map(|count| count.to_string())),
        ("tokens", limits.tokens.map(|count| count.to_string())),
        ("cost", dollars),
    ];
    let entries: Vec<String> = entries
        .into_iter()
        .filter_map(|(name, value)| Some(format!("{name}: {}", value?)))
        .collect();
    (!entries.is_empty()).then(|| format!("{{ {} }}", entries.join(", ")))
}

/// `text` as a YAML value, in quotes only where it would be read as something else.
fn scalar(text: &str) -> String {
    let other_words = ["yes", "no", "on", "off", "y", "n"];
    let plain = !text.contains(['\n', '#', '\''])
        && !other_words.contains(&text.to_ascii_lowercase().as_str())
        && definition::read(&format!("value: {text}\n"))
            .is_ok_and(|front| front.get("value").and_then(Value::as_str) == Some(text));
    match plain {
        true => text.to_owned(),
        // A JSON string is a double-quoted one of YAML.
        false => Value::from(text).to_string(),
    }
}

/// Set the field `key` of the mapping `yaml` to `value`, or take it out. Every other line
/// stays as it is.
fn put(yaml: &mut String, key: &str, value: Option<&str>) {
    let mut lines: Vec<&str> = yaml.split_inclusive('\n').collect();
    let starts = |line: &str| {
        let rest = line.strip_prefix(key).map(str::trim_start);
        rest.is_some_and(|rest| rest.starts_with(':'))
    };
    let line = value.map(|value| format!("{key}: {value}\n"));
    match lines.iter().position(|line| starts(line)) {
        Some(at) => {
            let goes_on = |line: &&&str| line.starts_with([' ', '\t', '-', '\n', '\r']);
            let mut end = at + 1 + lines[at + 1..].iter().take_while(goes_on).count();
            // The empty lines after it are not part of it.
            while end > at + 1 && lines[end - 1].trim().is_empty() {
                end -= 1;
            }
            lines.splice(at..end, line.as_deref());
        }
        None => lines.extend(line.as_deref()),
    }
    *yaml = lines.concat();
}

#[cfg(test)]
mod tests;
