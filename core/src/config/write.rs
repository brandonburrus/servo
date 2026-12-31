//! Writing one key, or the whole text, of the user config.
//!
//! A write keeps what the person wrote around the change: comments, trailing
//! commas, the order of keys, a byte-order mark, and the file's mode. A key is
//! edited through jsonc-parser's CST rather than parsed and serialized again, so
//! nothing the edit did not name moves. Writes take the same lock and atomic
//! rename that plugin enable/disable uses, and a candidate is checked under that
//! lock, so two edits that are each acceptable alone cannot combine unchecked.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use jsonc_parser::cst::{
    CstContainerNode, CstInputValue, CstNode, CstObject, CstObjectProp, CstRootNode,
};
use serde_json::{Map, Value};

use super::error::ConfigError;
use super::files::{self, ConfigEdit};
use super::keys;

/// The user file as it stands: its text (`None` when there is no file), and the
/// settings it parses to (an empty object when there is none).
pub(super) fn read(path: &Path) -> Result<(Option<String>, Value), ConfigError> {
    let text = read_text(path)?;
    let value = match &text {
        Some(text) => parse(path, text)?,
        None => Value::Object(Map::new()),
    };
    Ok((text, value))
}

/// Make every one of `edits` in one write, each a key and the value it is set to, or
/// `None` to remove it, when `check` accepts the settings before and after.
pub(super) fn edit_keys_if<E: From<ConfigError>>(
    path: &Path,
    edits: &[(Vec<String>, Option<Value>)],
    check: impl FnOnce(&Value, &Value) -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    let target = target(path)?;
    let _lock = files::lock_config(&target, None)?;
    let (text, before) = read(path)?;
    let mut text = text.unwrap_or_else(|| super::NEW_CONFIG_FILE.to_owned());
    for (key, value) in edits {
        text = edit_text(&text, key, value.as_ref())
            .map_err(|(problem, hint)| ConfigError::file(path, problem, hint))?;
    }
    let after = parse(path, &text)?;
    check(&before, &after)?;
    files::write_atomic(&target, &text)?;
    Ok(ConfigEdit {
        path: path.to_path_buf(),
        changed: before != after,
    })
}

/// Set `key` to `value` (`Some`) or remove it (`None`) in the user file at
/// `path`, writing only when `check` accepts the settings the edit produces.
///
/// An edit that changes nothing is reported unchanged without asking `check` or
/// creating the file.
pub(super) fn edit_key_if<E: From<ConfigError>>(
    path: &Path,
    key: &[String],
    value: Option<&Value>,
    check: impl FnOnce(&Value) -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    // Asked before locking so that an edit with nothing to do creates nothing,
    // not even the lock file.
    if candidate(path, key, value)?.is_none() {
        return Ok(unchanged(path));
    }
    let target = target(path)?;
    let _lock = files::lock_config(&target, None)?;
    // Asked again under the lock: another process may have written since.
    let Some((text, settings)) = candidate(path, key, value)? else {
        return Ok(unchanged(path));
    };
    check(&settings)?;
    files::write_atomic(&target, &text)?;
    Ok(ConfigEdit {
        path: path.to_path_buf(),
        changed: true,
    })
}

/// Replace the whole user file with `text`, as long as it still holds
/// `expected` (`None` for no file) and `check` accepts what `text` parses to.
///
/// `source` names `text` in a syntax error: an editor's draft is somewhere other
/// than the file it will replace.
pub(super) fn replace_if<E: From<ConfigError>>(
    path: &Path,
    expected: Option<&str>,
    text: &str,
    source: &Path,
    check: impl FnOnce(&Value) -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    let settings = parse(source, text)?;
    if expected == Some(text) {
        return Ok(unchanged(path));
    }
    let target = target(path)?;
    let _lock = files::lock_config(&target, None)?;
    if read_text(path)?.as_deref() != expected {
        return Err(ConfigError::file(
            path,
            "changed while it was being edited",
            "edit it again, so your change is made to what the file holds now",
        )
        .into());
    }
    check(&settings)?;
    files::write_atomic(&target, text)?;
    Ok(ConfigEdit {
        path: path.to_path_buf(),
        changed: true,
    })
}

fn unchanged(path: &Path) -> ConfigEdit {
    ConfigEdit {
        path: path.to_path_buf(),
        changed: false,
    }
}

/// The file a write to `path` replaces, following links so a config kept
/// elsewhere stays linked.
fn target(path: &Path) -> Result<PathBuf, ConfigError> {
    files::link_target(path).map_err(|error| {
        ConfigError::file(
            path,
            format!("could not be written: its link could not be followed: {error}"),
            "check where the link points",
        )
    })
}

fn read_text(path: &Path) -> Result<Option<String>, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(ConfigError::file(
            path,
            format!("could not be read: {error}"),
            "check the file's permissions",
        )),
    }
}

/// Parse settings text, which has to hold an object (or nothing at all).
fn parse(source: &Path, text: &str) -> Result<Value, ConfigError> {
    let parsed = files::parse_jsonc(text).map_err(|error| {
        ConfigError::file(
            source,
            format!("is not valid JSONC: {error}"),
            "fix the syntax at the line and column above",
        )
    })?;
    let value = parsed.unwrap_or_else(|| Value::Object(Map::new()));
    if !value.is_object() {
        return Err(ConfigError::file(
            source,
            "must hold a JSON object at the top level",
            "wrap the settings in { }",
        ));
    }
    Ok(value)
}

/// The text and settings the edit produces, or `None` when it changes nothing.
fn candidate(
    path: &Path,
    key: &[String],
    value: Option<&Value>,
) -> Result<Option<(String, Value)>, ConfigError> {
    let (existing, before) = read(path)?;
    if existing.is_none() && value.is_none() {
        return Ok(None);
    }
    let text = existing.as_deref().unwrap_or(super::NEW_CONFIG_FILE);
    let updated = edit_text(text, key, value)
        .map_err(|(problem, hint)| ConfigError::file(path, problem, hint))?;
    let after = parse(path, &updated)?;
    // Compared as settings rather than text: writing what the file already says
    // is no change, however the CST would have laid the value out.
    Ok((after != before).then_some((updated, after)))
}

/// `text` with `key` set to `value`, or removed when `value` is `None`.
///
/// A `text` the config parser refuses is refused here too, so an edit never
/// returns a document that cannot be read back. The error is a problem and a
/// hint, for the caller to attach the file.
pub(crate) fn edit_text(
    text: &str,
    key: &[String],
    value: Option<&Value>,
) -> Result<String, (String, String)> {
    let (bom, body) = match text.strip_prefix('\u{feff}') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let invalid = |error: String| {
        (
            format!("is not valid JSONC: {error}"),
            "fix the syntax in the user config".to_owned(),
        )
    };
    // The CST keeps a number as text, so it accepts one the config parser cannot
    // hold, such as `1e999`.
    files::parse_jsonc(text).map_err(invalid)?;
    let root = CstRootNode::parse(body, &files::strict_options())
        .map_err(|error| invalid(error.to_string()))?;
    let (last, parents) = key
        .split_last()
        .ok_or_else(|| ("names no key".to_owned(), "name a key".to_owned()))?;
    match value {
        Some(value) => {
            let mut object = root.object_value_or_create().ok_or_else(|| {
                (
                    "must hold a JSON object at the top level".to_owned(),
                    "wrap the settings in { }".to_owned(),
                )
            })?;
            // An object a property is added to is laid out one property per
            // line, and so is every object around it: a new block inside a
            // one-line `{ "local": { ... } }` would otherwise open mid-line.
            if !holds(&object, key) {
                object.ensure_multiline();
                let mut around = object.clone();
                for segment in parents {
                    let Some(child) = around.object_value(segment) else {
                        break;
                    };
                    child.ensure_multiline();
                    around = child;
                }
            }
            for (depth, segment) in parents.iter().enumerate() {
                object = match last_property(&object, segment) {
                    None => object
                        .object_value_or_create(segment)
                        .expect("a property that was absent is created as an object"),
                    Some(prop) => match prop.value() {
                        Some(CstNode::Container(CstContainerNode::Object(child))) => child,
                        _ => {
                            let held = keys::display(&key[..=depth]);
                            return Err((
                                format!("holds {held} as something other than an object"),
                                format!("unset {held} first, or set it to an object"),
                            ));
                        }
                    },
                };
            }
            match last_property(&object, last) {
                Some(prop) => prop.set_value(input(value)),
                None => {
                    object.append(last, input(value));
                }
            }
        }
        None => {
            let Some(mut object) = root.object_value() else {
                return Ok(text.to_owned());
            };
            for segment in parents {
                match effective_object(&object, segment) {
                    Some(child) => object = child,
                    None => return Ok(text.to_owned()),
                }
            }
            for prop in matching_properties(&object, last) {
                prop.remove();
            }
        }
    }
    let mut out = root.to_string();
    // A file this edit creates ends its last line, as an editor would.
    if body.trim().is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(if bom { format!("\u{feff}{out}") } else { out })
}

/// `text` with `value` at the end of the list that stands at `key`.
pub(crate) fn add_to_list(
    text: &str,
    key: &[String],
    value: &Value,
) -> Result<String, (String, String)> {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let bom = &text[..text.len() - body.len()];
    let missing = || {
        let list = keys::display(key);
        (
            format!("holds no list {list}"),
            format!("make {list} a list"),
        )
    };
    let root = CstRootNode::parse(body, &files::strict_options())
        .map_err(|error| (format!("is not valid JSONC: {error}"), "fix it".to_owned()))?;
    let (last, parents) = key.split_last().ok_or_else(missing)?;
    let mut object = root.object_value().ok_or_else(missing)?;
    for segment in parents {
        object = effective_object(&object, segment).ok_or_else(missing)?;
    }
    let list = last_property(&object, last).and_then(|property| property.value());
    let Some(CstNode::Container(CstContainerNode::Array(list))) = list else {
        return Err(missing());
    };
    list.ensure_multiline();
    list.append(input(value));
    Ok(format!("{bom}{root}"))
}

/// Whether every segment of `key` is already a property under `root`.
fn holds(root: &CstObject, key: &[String]) -> bool {
    let Some((last, parents)) = key.split_last() else {
        return false;
    };
    let mut object = root.clone();
    for segment in parents {
        match effective_object(&object, segment) {
            Some(child) => object = child,
            None => return false,
        }
    }
    last_property(&object, last).is_some()
}

fn matching_properties(object: &CstObject, name: &str) -> Vec<CstObjectProp> {
    object
        .properties()
        .into_iter()
        .filter(|prop| prop.decoded_name().as_deref() == Some(name))
        .collect()
}

fn last_property(object: &CstObject, name: &str) -> Option<CstObjectProp> {
    matching_properties(object, name).pop()
}

fn effective_object(object: &CstObject, name: &str) -> Option<CstObject> {
    match last_property(object, name)?.value()? {
        CstNode::Container(CstContainerNode::Object(child)) => Some(child),
        _ => None,
    }
}

/// The CST's own value type for `value`.
fn input(value: &Value) -> CstInputValue {
    match value {
        Value::Null => CstInputValue::Null,
        Value::Bool(value) => CstInputValue::Bool(*value),
        Value::Number(number) => CstInputValue::Number(number.to_string()),
        Value::String(text) => CstInputValue::String(text.clone()),
        Value::Array(items) => CstInputValue::Array(items.iter().map(input).collect()),
        Value::Object(map) => CstInputValue::Object(
            map.iter()
                .map(|(name, value)| (name.clone(), input(value)))
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests;
