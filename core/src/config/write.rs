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
            "wrap the settings in `{ }`",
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
    let text = existing.as_deref().unwrap_or("");
    let updated = edit_text(text, key, value)
        .map_err(|(problem, hint)| ConfigError::file(path, problem, hint))?;
    let after = parse(path, &updated)?;
    // Compared as settings rather than text: writing what the file already says
    // is no change, however the CST would have laid the value out.
    Ok((after != before).then_some((updated, after)))
}

/// `text` with `key` set to `value`, or removed when `value` is `None`.
///
/// The error is a problem and a hint, for the caller to attach the file.
fn edit_text(
    text: &str,
    key: &[String],
    value: Option<&Value>,
) -> Result<String, (String, String)> {
    let (bom, body) = match text.strip_prefix('\u{feff}') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let root = CstRootNode::parse(body, &files::strict_options()).map_err(|error| {
        (
            format!("is not valid JSONC: {error}"),
            "fix the syntax in the user config".to_owned(),
        )
    })?;
    let (last, parents) = key
        .split_last()
        .ok_or_else(|| ("names no key".to_owned(), "name a key".to_owned()))?;
    match value {
        Some(value) => {
            let mut object = root.object_value_or_create().ok_or_else(|| {
                (
                    "must hold a JSON object at the top level".to_owned(),
                    "wrap the settings in `{ }`".to_owned(),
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
                                format!("holds `{held}` as something other than an object"),
                                format!("unset `{held}` first, or set it to an object"),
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
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn key(segments: &[&str]) -> Vec<String> {
        segments
            .iter()
            .map(|segment| (*segment).to_owned())
            .collect()
    }

    fn set(text: &str, path: &[&str], value: Value) -> String {
        edit_text(text, &key(path), Some(&value)).expect("the edit applies")
    }

    fn unset(text: &str, path: &[&str]) -> String {
        edit_text(text, &key(path), None).expect("the edit applies")
    }

    fn accept(_: &Value) -> Result<(), ConfigError> {
        Ok(())
    }

    #[test]
    fn setting_a_key_keeps_every_comment_and_trailing_comma() {
        let text = "{\n  // the model\n  \"model\": { \"default\": \"a/b\", },\n  /* tui */\n  \"tui\": {\n    \"bash_verbosity\": \"command\", // level\n  },\n}\n";
        let updated = set(text, &["tui", "bash_verbosity"], json!("output"));
        assert_eq!(
            updated,
            "{\n  // the model\n  \"model\": { \"default\": \"a/b\", },\n  /* tui */\n  \"tui\": {\n    \"bash_verbosity\": \"output\", // level\n  },\n}\n"
        );
    }

    #[test]
    fn setting_a_new_key_creates_its_parents() {
        let updated = set(
            "{\n  // keep\n}\n",
            &["providers", "openai", "base_url"],
            json!("http://x"),
        );
        assert!(updated.contains("// keep"), "{updated}");
        assert_eq!(
            files::parse_jsonc(&updated).unwrap().unwrap(),
            json!({"providers": {"openai": {"base_url": "http://x"}}})
        );
    }

    #[test]
    fn setting_into_an_empty_text_makes_a_whole_file() {
        let updated = set("", &["tui", "bash_verbosity"], json!("output"));
        assert!(updated.ends_with('\n'), "{updated:?}");
        assert_eq!(
            files::parse_jsonc(&updated).unwrap().unwrap(),
            json!({"tui": {"bash_verbosity": "output"}})
        );
        let commented = set("// only a comment\n", &["a"], json!(1));
        assert!(commented.starts_with("// only a comment"), "{commented}");
        assert_eq!(
            files::parse_jsonc(&commented).unwrap().unwrap(),
            json!({"a": 1})
        );
    }

    #[test]
    fn a_value_of_any_shape_is_written_and_escaped() {
        let updated = set(
            "{}",
            &["models", "gpt-4.1", "x"],
            json!({"a": [1, "q\"t", null, true]}),
        );
        assert_eq!(
            files::parse_jsonc(&updated).unwrap().unwrap(),
            json!({"models": {"gpt-4.1": {"x": {"a": [1, "q\"t", null, true]}}}})
        );
        let replaced = set(
            r#"{"bash": {"env_strip": ["A"]}}"#,
            &["bash", "env_strip"],
            json!(["B", "C"]),
        );
        assert_eq!(
            files::parse_jsonc(&replaced).unwrap().unwrap(),
            json!({"bash": {"env_strip": ["B", "C"]}})
        );
    }

    #[test]
    fn a_property_added_inside_one_line_objects_opens_them_all() {
        let text = "{\n  \"providers\": { \"local\": { \"base_url\": \"x\", }, }, // p\n}\n";
        let updated = set(
            text,
            &["providers", "local", "models", "m", "context_window"],
            json!(9),
        );
        assert_eq!(
            updated,
            "{\n  \"providers\": {\n    \"local\": {\n      \"base_url\": \"x\",\n      \"models\": {\n        \"m\": {\n          \"context_window\": 9\n        }\n      },\n    },\n  }, // p\n}\n"
        );
        // Replacing a value that is there keeps a one-line object on one line.
        let replaced = set("{ \"a\": { \"b\": 1 } }", &["a", "b"], json!(2));
        assert_eq!(replaced, "{ \"a\": { \"b\": 2 } }");
    }

    #[test]
    fn a_byte_order_mark_survives_an_edit() {
        let updated = set("\u{feff}{\"a\": 1}", &["b"], json!(2));
        assert!(updated.starts_with('\u{feff}'), "{updated:?}");
        assert_eq!(
            files::parse_jsonc(&updated).unwrap().unwrap(),
            json!({"a": 1, "b": 2})
        );
    }

    #[test]
    fn setting_under_a_scalar_is_refused_naming_it() {
        let (problem, hint) = edit_text(
            r#"{"model": "a/b"}"#,
            &key(&["model", "default"]),
            Some(&json!("x")),
        )
        .unwrap_err();
        assert!(problem.contains("`model`"), "{problem}");
        assert!(hint.contains("unset `model`"), "{hint}");
        let (problem, _) = edit_text("[1]", &key(&["a"]), Some(&json!(1))).unwrap_err();
        assert!(problem.contains("JSON object"), "{problem}");
        let (problem, _) = edit_text("{ nope", &key(&["a"]), Some(&json!(1))).unwrap_err();
        assert!(problem.contains("not valid JSONC"), "{problem}");
    }

    #[test]
    fn removing_a_key_keeps_its_neighbours_and_their_comments() {
        let text = "{\n  // tui\n  \"tui\": {\n    \"bash_verbosity\": \"output\", // gone\n    \"transcript_verbosity\": \"full\", // kept\n  },\n}\n";
        let updated = unset(text, &["tui", "bash_verbosity"]);
        assert!(updated.contains("// tui"), "{updated}");
        assert!(updated.contains("// kept"), "{updated}");
        assert_eq!(
            files::parse_jsonc(&updated).unwrap().unwrap(),
            json!({"tui": {"transcript_verbosity": "full"}})
        );
    }

    #[test]
    fn removing_the_last_key_of_a_block_keeps_the_block() {
        let updated = unset(
            r#"{"tui": {"bash_verbosity": "output"}}"#,
            &["tui", "bash_verbosity"],
        );
        assert_eq!(
            files::parse_jsonc(&updated).unwrap().unwrap(),
            json!({"tui": {}})
        );
    }

    #[test]
    fn removing_a_key_that_is_not_there_leaves_the_text_alone() {
        for (text, path) in [
            (r#"{"a": 1}"#, &["b"][..]),
            (r#"{"a": 1}"#, &["a", "b"][..]),
            (r#"{"a": {"c": 1}}"#, &["a", "b"][..]),
            ("", &["a"][..]),
            ("// nothing", &["a"][..]),
        ] {
            assert_eq!(unset(text, path), text);
        }
    }

    #[test]
    fn an_edit_writes_the_file_privately_and_reports_the_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("home/config.json");
        let edit = edit_key_if(
            &path,
            &key(&["tui", "bash_verbosity"]),
            Some(&json!("output")),
            accept,
        )
        .unwrap();
        assert!(edit.changed);
        assert_eq!(
            read(&path).unwrap().1,
            json!({"tui": {"bash_verbosity": "output"}})
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let again = edit_key_if(
            &path,
            &key(&["tui", "bash_verbosity"]),
            Some(&json!("output")),
            accept,
        )
        .unwrap();
        assert!(!again.changed);
    }

    #[test]
    fn removing_from_a_missing_file_creates_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let edit = edit_key_if(&path, &key(&["a"]), None, accept).unwrap();
        assert!(!edit.changed);
        assert!(!path.exists());
        assert_eq!(
            fs::read_dir(dir.path()).unwrap().count(),
            0,
            "no lock file either"
        );
    }

    #[test]
    fn a_refused_candidate_leaves_the_file_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, "{ \"a\": 1 } // note\n").unwrap();
        let seen = std::cell::RefCell::new(None);
        let error = edit_key_if(&path, &key(&["b"]), Some(&json!(2)), |candidate| {
            *seen.borrow_mut() = Some(candidate.clone());
            Err(ConfigError::global("no", "never"))
        })
        .unwrap_err();
        assert_eq!(error.problem(), "no");
        assert_eq!(seen.into_inner(), Some(json!({"a": 1, "b": 2})));
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ \"a\": 1 } // note\n");
    }

    #[test]
    fn an_unreadable_file_is_reported_rather_than_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, "{ broken").unwrap();
        let error = edit_key_if(&path, &key(&["a"]), Some(&json!(1)), accept).unwrap_err();
        assert!(error.problem().contains("not valid JSONC"), "{error}");
        fs::write(&path, "[]").unwrap();
        let error = read(&path).unwrap_err();
        assert!(error.problem().contains("JSON object"), "{error}");
        let directory = dir.path().join("dir");
        fs::create_dir(&directory).unwrap();
        assert!(
            read(&directory)
                .unwrap_err()
                .problem()
                .contains("could not be read")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_config_is_written_at_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.json");
        fs::write(&real, "{}").unwrap();
        let link = dir.path().join("config.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        edit_key_if(&link, &key(&["a"]), Some(&json!(1)), accept).unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(read(&real).unwrap().1, json!({"a": 1}));
    }

    #[test]
    fn a_replacement_is_written_when_the_file_is_still_what_was_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let draft = dir.path().join("draft.json");
        fs::write(&path, "{}\n").unwrap();
        let edit = replace_if(
            &path,
            Some("{}\n"),
            "{ \"a\": 1 } // mine\n",
            &draft,
            accept,
        )
        .unwrap();
        assert!(edit.changed);
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ \"a\": 1 } // mine\n");
        let same = replace_if(
            &path,
            Some("{ \"a\": 1 } // mine\n"),
            "{ \"a\": 1 } // mine\n",
            &draft,
            accept,
        )
        .unwrap();
        assert!(!same.changed);
    }

    #[test]
    fn a_replacement_creates_a_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let edit = replace_if(&path, None, "{\"a\": 1}\n", &path, accept).unwrap();
        assert!(edit.changed);
        assert_eq!(read(&path).unwrap().1, json!({"a": 1}));
    }

    #[test]
    fn a_replacement_is_refused_when_the_file_moved_on_or_the_draft_is_broken() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let draft = dir.path().join("draft.json");
        fs::write(&path, "{\"b\": 2}").unwrap();
        let moved = replace_if(&path, Some("{}"), "{\"a\": 1}", &draft, accept).unwrap_err();
        assert!(
            moved
                .problem()
                .contains("changed while it was being edited"),
            "{moved}"
        );
        let broken = replace_if(&path, Some("{\"b\": 2}"), "{ nope", &draft, accept).unwrap_err();
        assert_eq!(broken.source(), Some(draft.display().to_string().as_str()));
        let refused = replace_if(&path, Some("{\"b\": 2}"), "{}", &draft, |_| {
            Err(ConfigError::global("no", "never"))
        })
        .unwrap_err();
        assert_eq!(refused.problem(), "no");
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"b\": 2}");
    }

    #[test]
    fn duplicate_properties_edit_and_remove_the_effective_last_property() {
        let before =
            r#"{"model":{"default":"first","default":"second"},"model":{"default":"older"}}"#;
        let updated = set(before, &["model", "default"], json!("new"));
        assert_eq!(
            files::parse_jsonc(&updated).unwrap(),
            Some(json!({"model": {"default": "new"}}))
        );

        let removed = unset(r#"{"a":1,"a":2}"#, &["a"]);
        assert_eq!(files::parse_jsonc(&removed).unwrap(), Some(json!({})));

        let nested = unset(r#"{"a":{"b":1},"a":{"b":2}}"#, &["a", "b"]);
        assert_eq!(files::parse_jsonc(&nested).unwrap(), Some(json!({"a": {}})));
    }
}
