//! Writing one key, or the whole text, of the user config.
//!
//! A write keeps what the person wrote around the change: comments, trailing
//! commas, the order of keys, a byte-order mark, and the file's mode. A key is
//! edited through jsonc-parser's CST rather than parsed and serialized again, so
//! nothing the edit did not name moves. Writes take the same lock and atomic
//! rename that plugin enable/disable uses, and a candidate is checked under that
//! lock, so two edits that are each acceptable alone cannot combine unchecked.

use std::path::Path;

use jsonc_parser::cst::{
    CstArray, CstContainerNode, CstInputValue, CstNode, CstObject, CstObjectProp, CstRootNode,
};
use serde_json::{Map, Value};

use super::error::ConfigError;
use super::files::{self, ConfigEdit};
use super::keys;

/// The user file as it stands: its text (`None` when there is no file), and the
/// settings it parses to (an empty object when there is none).
pub(super) fn read(path: &Path) -> Result<(Option<String>, Value), ConfigError> {
    let text = files::read_text(path)?;
    let value = settings_of(path, text.as_deref())?;
    Ok((text, value))
}

/// Make every one of `edits` in one write, each a key and the value it is set to, or
/// `None` to remove it, when `check` accepts the settings before and after. Edits that change
/// no setting are checked too, and write nothing.
pub(super) fn edit_keys_if<E: From<ConfigError>>(
    path: &Path,
    edits: &[(Vec<String>, Option<Value>)],
    check: impl FnOnce(&Value, &Value) -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    let mut check = Some(check);
    let edit = files::locked_edit::<E>(
        files::Place::of_user(path),
        |text| edited(path, text, edits),
        |replaced, write| {
            let before = settings_of(path, replaced.old.as_deref())?;
            let after = settings_of(path, replaced.new.as_deref())?;
            check
                .take()
                .map_or(Ok(()), |check| check(&before, &after))?;
            Ok(write()?)
        },
    )?;
    if let Some(check) = check {
        let (_, settings) = read(path)?;
        check(&settings, &settings)?;
    }
    Ok(edit)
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
    let edits = [(key.to_vec(), value.cloned())];
    files::locked_edit::<E>(
        files::Place::of_user(path),
        |text| edited(path, text, &edits),
        |replaced, write| {
            check(&settings_of(path, replaced.new.as_deref())?)?;
            Ok(write()?)
        },
    )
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
    let settings = files::parse_settings(source, text)?;
    if expected == Some(text) {
        return Ok(ConfigEdit {
            path: path.to_path_buf(),
            changed: false,
        });
    }
    files::locked_edit::<E>(
        files::Place::of_user(path),
        |there| match there == expected {
            true => Ok(Some(Some(text.to_owned()))),
            false => Err(ConfigError::file(
                path,
                "changed while it was being edited",
                "edit it again, so your change is made to what the file holds now",
            )),
        },
        |_, write| {
            check(&settings)?;
            Ok(write()?)
        },
    )
}

/// The settings in `text` of the file at `path`, and none when there is no file.
fn settings_of(path: &Path, text: Option<&str>) -> Result<Value, ConfigError> {
    text.map_or_else(
        || Ok(Value::Object(Map::new())),
        |text| files::parse_settings(path, text),
    )
}

/// What `edits` make of `text`, or `None` when they change no setting.
fn edited(
    path: &Path,
    text: Option<&str>,
    edits: &[(Vec<String>, Option<Value>)],
) -> Result<Option<Option<String>>, ConfigError> {
    let before = settings_of(path, text)?;
    if text.is_none() && edits.iter().all(|(_, value)| value.is_none()) {
        return Ok(None);
    }
    let mut new = text.unwrap_or(super::NEW_CONFIG_FILE).to_owned();
    for (key, value) in edits {
        new = edit_text(&new, key, value.as_ref())
            .map_err(|(problem, hint)| ConfigError::file(path, problem, hint))?;
    }
    // Compared as settings rather than text: writing what the file already says
    // is no change, however the CST would have laid the value out.
    Ok((files::parse_settings(path, &new)? != before).then_some(Some(new)))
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
                Some(prop) => match (prop.value(), value) {
                    (
                        Some(CstNode::Container(CstContainerNode::Array(list))),
                        Value::Array(items),
                    ) if !items.is_empty() => set_list(&list, items),
                    _ => prop.set_value(input(value)),
                },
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

/// Make `list` hold `items`. What stands before and after the change stays as it is written, with
/// the comments beside it.
fn set_list(list: &CstArray, items: &[Value]) {
    let held = list.elements();
    let is = |(one, item): &(&CstNode, &Value)| {
        files::parse_jsonc(&one.to_string()).is_ok_and(|one| one.as_ref() == Some(*item))
    };
    let first = held.iter().zip(items).take_while(is).count();
    let (held, items) = (&held[first..], &items[first..]);
    let (ends, last) = (held.iter().rev(), items.iter().rev());
    let after = ends.zip(last).take_while(is).count();
    let (held, items) = (&held[..held.len() - after], &items[..items.len() - after]);
    let both = held.len().min(items.len());
    for (at, item) in items.iter().enumerate().skip(both) {
        list.insert(first + at, input(item));
    }
    for one in &held[both..] {
        one.clone().remove();
    }
    for (at, (one, item)) in held.iter().zip(items).enumerate() {
        match one.clone() {
            CstNode::Container(CstContainerNode::Object(one)) => {
                one.replace_with(input(item));
            }
            one => {
                one.remove();
                list.insert(first + at, input(item));
            }
        }
    }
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
