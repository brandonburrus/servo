//! A `SKILL.md` file: its frontmatter, the rules the Agent Skills specification
//! puts on it, and its body.
//!
//! The specification is at <https://agentskills.io/specification>. A file that
//! breaks a rule here is not loaded, and the rule it broke is the reason reported.

use serde_json::{Map, Value};
use servo_agent_sdk::set_yaml_field;

/// The longest `name` the specification allows.
const NAME_MAX: usize = 64;

/// The longest `description` the specification allows.
const DESCRIPTION_MAX: usize = 1024;

/// The longest `compatibility` the specification allows.
const COMPATIBILITY_MAX: usize = 500;

/// The longest `argument-hint` that is shown whole. It sits in `/help`'s usage
/// column, which has room for a few words and not for a description.
const HINT_MAX: usize = 80;

/// A valid skill file, split into the fields Servo reads and the instructions.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Parsed {
    pub(crate) name: String,
    pub(crate) description: String,
    /// What a person is shown after `/<name>`: `[issue-number]`. Not a rule on
    /// what they may type.
    pub(crate) argument_hint: Option<String>,
    /// False when `disable-model-invocation` is true: only a person runs it.
    pub(crate) model_invocable: bool,
    /// False when `user-invocable` is false: only the model loads it.
    pub(crate) user_invocable: bool,
    /// The text after the frontmatter, without its leading blank lines.
    pub(crate) body: String,
}

/// Read a skill file whose directory is called `dir_name`.
///
/// The problem is a phrase that completes "this skill was skipped: ...".
pub(crate) fn parse(text: &str, dir_name: &str) -> Result<Parsed, String> {
    let (yaml, body) = split(text)?;
    let front = frontmatter(yaml)?;

    let name = text_field(&front, "name")?.unwrap_or_default();
    check_name(&name, dir_name)?;

    let description = text_field(&front, "description")?.unwrap_or_default();
    if description.is_empty() {
        return Err("description is missing or empty".to_owned());
    }
    if description.chars().count() > DESCRIPTION_MAX {
        return Err(format!(
            "description is longer than {DESCRIPTION_MAX} characters"
        ));
    }

    // Fields Servo does not read are still checked against the specification: a
    // skill that breaks a rule is skipped for it, not quietly loaded.
    if let Some(compatibility) = text_field(&front, "compatibility")? {
        if compatibility.is_empty() {
            return Err("compatibility is empty".to_owned());
        }
        if compatibility.chars().count() > COMPATIBILITY_MAX {
            return Err(format!(
                "compatibility is longer than {COMPATIBILITY_MAX} characters"
            ));
        }
    }
    check_metadata(&front)?;

    let argument_hint = hint(&front)?;
    let model_invocable = !flag(&front, "disable-model-invocation", false)?;
    let user_invocable = flag(&front, "user-invocable", true)?;

    Ok(Parsed {
        name,
        description,
        argument_hint,
        model_invocable,
        user_invocable,
        body: without_leading_blank_lines(body).to_owned(),
    })
}

/// Read the skill `name` of an Agent Plugin, which the name comes from.
///
/// Those are written for agents that ask for less than the specification does, so here a
/// description that is too long is cut, one that is missing is the first line of the text, and
/// the frontmatter can be left out.
pub(crate) fn parse_packaged(name: &str, text: &str) -> Result<Parsed, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let opens = text
        .lines()
        .next()
        .is_some_and(|line| line.trim_end() == "---");
    let (front, body) = match opens {
        true => {
            let (yaml, body) = split(text)?;
            (frontmatter(yaml)?, body)
        }
        false => (Map::new(), text),
    };
    let described = text_field(&front, "description")?.filter(|text| !text.is_empty());
    let first_words = || {
        let mut lines = body.lines().map(|line| line.trim_start_matches('#').trim());
        lines.find(|line| !line.is_empty()).unwrap_or(name)
    };
    let description = described.unwrap_or_else(|| first_words().to_owned());
    Ok(Parsed {
        name: name.to_owned(),
        description: cut(&description, DESCRIPTION_MAX),
        argument_hint: hint(&front)?,
        model_invocable: !flag(&front, "disable-model-invocation", false)?,
        user_invocable: flag(&front, "user-invocable", true)?,
        body: without_leading_blank_lines(body).to_owned(),
    })
}

/// Read a skill file that is in no directory yet, with the names of the fields that it has
/// besides its name and description.
pub(crate) fn parse_draft(text: &str) -> Result<(Parsed, Vec<String>), String> {
    let mut front = frontmatter(split(text)?.0)?;
    let name = text_field(&front, "name")?.unwrap_or_default();
    front.retain(|key, _| !matches!(key.as_str(), "name" | "description"));
    let others = front.into_iter().map(|(key, _)| key).collect();
    Ok((parse(text, &name)?, others))
}

/// The skill file that says `name`, `description`, and `body`, made from `old`, whose other
/// fields, comments, and order stay.
pub(crate) fn written(
    old: Option<&str>,
    name: &str,
    description: &str,
    body: &str,
) -> Result<String, String> {
    let (yaml, was_body) = match old {
        Some(old) => split(old)?,
        None => ("name:\ndescription:\n", ""),
    };
    let was = old.map(parse_draft).transpose()?;
    let mut yaml = yaml.to_owned();
    if was.as_ref().is_none_or(|(was, _)| was.name != name) {
        set_yaml_field(&mut yaml, "name", Some(name));
    }
    if was
        .as_ref()
        .is_none_or(|(was, _)| was.description != description)
    {
        set_yaml_field(&mut yaml, "description", Some(&scalar(description)));
    }
    let body = match body.trim() == was_body.trim() {
        true => was_body.to_owned(),
        false => format!("\n{}\n", body.trim()),
    };
    let text = format!("---\n{yaml}---\n{body}");
    // Read again, since a field may not be where it seems to be.
    let (is, others) = parse_draft(&text)?;
    let holds = is.name == name && is.description == description && is.body.trim() == body.trim();
    match holds && was.is_none_or(|(_, were)| were == others) {
        true => Ok(text),
        false => Err("its file is written in a way that only an editor can change".to_owned()),
    }
}

/// `text` as a YAML value, in quotes only where it would be read as something else.
fn scalar(text: &str) -> String {
    let is_plain = read(&format!("value: {text}\n"))
        .is_ok_and(|front| front.get("value").and_then(Value::as_str) == Some(text));
    match is_plain && !text.contains(['\n', '#', '\'']) {
        true => text.to_owned(),
        // A JSON string is a double-quoted one of YAML.
        false => Value::from(text).to_string(),
    }
}

/// What a person is shown after the name, on one line that has room for it.
fn hint(front: &Map<String, Value>) -> Result<Option<String>, String> {
    let hint = text_field(front, "argument-hint")?.map(|hint| one_line(&hint));
    Ok(hint
        .filter(|hint| !hint.is_empty())
        .map(|hint| cut(&hint, HINT_MAX)))
}

/// `text` cut to `max` characters, with `...` where it was cut.
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max - 3).collect();
    format!("{}...", kept.trim_end())
}

/// A field that holds text, trimmed. A number or a boolean is the text it was
/// written as, so `name: 123` is the name `123`; a list or a mapping is an error.
fn text_field(front: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match front.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.trim().to_owned())),
        Some(Value::Number(number)) => Ok(Some(number.to_string())),
        Some(Value::Bool(value)) => Ok(Some(value.to_string())),
        Some(_) => Err(format!("{key} must be text")),
    }
}

/// `metadata` is a mapping from names to text that Servo never reads. A list, or a
/// value that is itself a list or a mapping, breaks the rule; a number or a
/// boolean is the text it was written as, the way `version: 1.0` is written.
fn check_metadata(front: &Map<String, Value>) -> Result<(), String> {
    match front.get("metadata") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::Object(entries))
            if entries.values().all(|value| {
                matches!(value, Value::String(_) | Value::Number(_) | Value::Bool(_))
            }) =>
        {
            Ok(())
        }
        Some(_) => Err("metadata must be a mapping of names to text".to_owned()),
    }
}

/// A field that is true or false, and the default only when it is absent. A value
/// that is anything else, an empty one included, is an error rather than the
/// default: `disable-model-invocation: ture`, or the same with nothing after it,
/// that quietly let the model invoke a skill its author meant to hold back would
/// be the worse mistake.
fn flag(front: &Map<String, Value>, key: &str, default: bool) -> Result<bool, String> {
    match front.get(key) {
        None => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(Value::String(text)) if text.trim().eq_ignore_ascii_case("true") => Ok(true),
        Some(Value::String(text)) if text.trim().eq_ignore_ascii_case("false") => Ok(false),
        Some(_) => Err(format!("{key} must be true or false")),
    }
}

/// A description as one line, which is what an index or a listing has room for.
pub(crate) fn one_line(description: &str) -> String {
    description.split_whitespace().collect::<Vec<_>>().join(" ")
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
    let yaml = literal_hint(yaml);
    match read(&yaml) {
        Ok(front) => Ok(front),
        Err(problem) => {
            // An unquoted value with a colon in it is not YAML, and is the commonest
            // way a skill written for a more forgiving client fails: "Use when: ...".
            // Quoting the two fields this reads as text and trying once more loads it
            // without loosening anything else.
            if let Some(requoted) = requote(&yaml)
                && let Ok(front) = read(&requoted)
            {
                return Ok(front);
            }
            Err(format!("the frontmatter is not valid YAML: {problem}"))
        }
    }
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
        Err(error) => Err(first_line(&error.to_string()).to_owned()),
    }
}

/// The frontmatter with a plain `argument-hint:` value made a quoted string.
///
/// The hint is text for a person, and the way it is usually written is not text
/// to YAML: `[issue-number]` is a list, and `[filename] [format]` is not valid.
/// Reading the value as written is what the author meant, so it is quoted before
/// the parse and never depends on the retry. A value already quoted, or written as
/// a block scalar, is left alone.
fn literal_hint(yaml: &str) -> String {
    yaml.lines()
        .map(|line| {
            let Some(value) = line.strip_prefix("argument-hint:") else {
                return line.to_owned();
            };
            let value = value.trim();
            if value.is_empty() || value.starts_with(['"', '\'', '|', '>']) {
                return line.to_owned();
            }
            format!("argument-hint: '{}'", value.replace('\'', "''"))
        })
        .collect::<Vec<_>>()
        .join("\n")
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

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or(text).trim()
}

fn check_name(name: &str, dir_name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("name is missing or empty".to_owned());
    }
    if name.chars().count() > NAME_MAX {
        return Err(format!("name is longer than {NAME_MAX} characters"));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err("name may only use lowercase letters, digits, and hyphens".to_owned());
    }
    if name.starts_with('-') || name.ends_with('-') {
        return Err("name may not start or end with a hyphen".to_owned());
    }
    if name.contains("--") {
        return Err("name may not contain consecutive hyphens".to_owned());
    }
    if name != dir_name {
        return Err(format!(
            "name is {name} but its directory is {dir_name}; they must match"
        ));
    }
    Ok(())
}

fn without_leading_blank_lines(body: &str) -> &str {
    let mut rest = body;
    while let Some(end) = rest.find('\n') {
        if !rest[..end].trim().is_empty() {
            break;
        }
        rest = &rest[end + 1..];
    }
    rest
}

#[cfg(test)]
mod tests;
