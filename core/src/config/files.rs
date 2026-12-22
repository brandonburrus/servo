//! Finding, reading, and merging the files that make up the config layers.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use jsonc_parser::ast::{ObjectProp, Value as AstValue};
use jsonc_parser::common::Ranged;
use jsonc_parser::{CollectOptions, JsonValue, ParseOptions, parse_to_ast, parse_to_value};
use nix::fcntl::{Flock, FlockArg};
use serde_json::{Map, Number, Value};

use super::error::ConfigError;
use super::schema;

/// The file name a project uses, at the repository root and in any directory
/// between it and the working directory.
pub(super) use servo_agent_sdk::PROJECT_FILE;

/// The path segments of a value, keyed by JSON property names rather than dotted
/// strings so an id containing a dot is still one segment.
pub(super) type KeyPath = Vec<String>;

/// The source file each merged key came from, plus the first file that introduced
/// an object block.
pub(super) type Origins = BTreeMap<KeyPath, PathBuf>;

/// Where the user layer lives.
///
/// `SERVO_CONFIG` replaces the whole path; `SERVO_HOME` replaces `~/.servo`. An
/// empty value counts as unset, because an empty variable from a shell script is
/// almost never meant literally.
pub(super) fn user_config_path(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    fn value<'a>(env: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
        env.get(name).map(String::as_str).filter(|v| !v.is_empty())
    }

    if let Some(path) = value(env, "SERVO_CONFIG") {
        return Some(PathBuf::from(path));
    }
    servo_home(env).map(|home| home.join("config.json"))
}

/// The directory servo keeps its own state in: sessions, and the default config.
///
/// `SERVO_HOME` replaces it; an empty value counts as unset, as it does for the
/// config path, so the two never disagree about which home is in use.
pub(super) fn servo_home(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    let value = |name: &str| env.get(name).map(String::as_str).filter(|v| !v.is_empty());
    if let Some(home) = value("SERVO_HOME") {
        return Some(PathBuf::from(home));
    }
    value("HOME").map(|home| PathBuf::from(home).join(".servo"))
}

/// The dedicated user keybind file. No project-level file exists in this design.
#[allow(dead_code)]
pub(super) fn user_keybinds_path(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    servo_home(env).map(|home| home.join("keybinds.json"))
}

/// The directory user theme files live in.
pub(super) fn user_themes_dir(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    servo_home(env).map(|home| home.join("themes"))
}

/// Every project file from the repository root down to `cwd`, in that order.
///
/// Nearer files win because they are merged later. Outside a repository only the
/// working directory is checked, so running `servo` in `/tmp` does not pick up a
/// file from an unrelated ancestor.
pub(super) fn project_files(cwd: &Path) -> Vec<PathBuf> {
    let dirs = match repository_root(cwd) {
        Some(root) => {
            let mut chain: Vec<PathBuf> = cwd
                .ancestors()
                .take_while(|dir| *dir != root.as_path())
                .map(Path::to_path_buf)
                .collect();
            chain.push(root);
            chain.reverse();
            chain
        }
        None => vec![cwd.to_path_buf()],
    };
    dirs.into_iter()
        .map(|dir| dir.join(PROJECT_FILE))
        .filter(|path| path.is_file())
        .collect()
}

/// The nearest ancestor holding `.git`.
///
/// A worktree's `.git` is a file rather than a directory, so existence is the test.
pub(super) fn repository_root(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Parse JSONC: comments and trailing commas are allowed; every other JSON5
/// extension (single quotes, bare property names, missing commas, hex, unary
/// plus, bare decimals, non-finite numbers, extended escapes) is refused.
pub(super) fn strict_options() -> ParseOptions {
    ParseOptions {
        allow_comments: true,
        allow_loose_object_property_names: false,
        allow_trailing_commas: true,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_non_finite_numbers: false,
        allow_extended_string_escapes: false,
    }
}

pub(super) fn parse_jsonc(text: &str) -> Result<Option<Value>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let options = strict_options();
    let value = parse_to_value(text, &options).map_err(|error| error.to_string())?;
    value.map(convert).transpose()
}

fn convert(value: JsonValue<'_>) -> Result<Value, String> {
    Ok(match value {
        JsonValue::String(text) => Value::String(text.into_owned()),
        JsonValue::Number(text) => Value::Number(
            Number::from_str(text).map_err(|error| format!("invalid number `{text}`: {error}"))?,
        ),
        JsonValue::Boolean(value) => Value::Bool(value),
        JsonValue::Null => Value::Null,
        JsonValue::Array(values) => Value::Array(
            values
                .into_iter()
                .map(convert)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        JsonValue::Object(properties) => {
            let mut map = Map::new();
            for (key, value) in properties {
                map.insert(key.into_owned(), convert(value)?);
            }
            Value::Object(map)
        }
    })
}

/// Record the origin of every key in `value`, including object blocks.
pub(super) fn collect_origins(value: &Value, path: &mut KeyPath, origin: &Path, out: &mut Origins) {
    if let Value::Object(map) = value {
        for (key, child) in map {
            path.push(key.clone());
            out.insert(path.clone(), origin.to_path_buf());
            collect_origins(child, path, origin, out);
            path.pop();
        }
    }
}

/// Read and validate one layer. A missing file is not an error: every layer is
/// optional, and the required keys are checked once after all of them merge.
///
/// The returned origins map each key path to the file that supplied that layer's
/// value. A comments-only file is an empty settings object.
pub(super) fn read_layer(
    path: &Path,
    is_project: bool,
) -> Result<Option<(Value, Origins)>, ConfigError> {
    let Some(value) = parse_file(path)? else {
        return Ok(None);
    };
    schema::check_layer(&value, path, is_project)?;
    let mut origins = Origins::new();
    collect_origins(&value, &mut Vec::new(), path, &mut origins);
    Ok(Some((value, origins)))
}

/// One config file the effective configuration was merged from, kept whole so a
/// plugin can be told what each file said on its own.
#[derive(Clone)]
pub(super) struct LayerSource {
    pub(super) scope: servo_agent_sdk::ConfigScope,
    pub(super) path: PathBuf,
    pub(super) value: Value,
}

/// A parsed project layer whose trust-gated keys have not been accepted yet.
pub(super) struct ProjectLayer {
    pub(super) path: PathBuf,
    pub(super) value: Value,
    pub(super) origins: Origins,
    pub(super) gated: Vec<KeyPath>,
}

/// Parse and security-check a project layer, recording which plugin/built-in
/// keys wait for the project-trust decision.
pub(super) fn read_project_layer(path: &Path) -> Result<Option<ProjectLayer>, ConfigError> {
    let Some(value) = parse_file(path)? else {
        return Ok(None);
    };
    let gated = schema::scan_project(&value, path)?;
    let mut origins = Origins::new();
    collect_origins(&value, &mut Vec::new(), path, &mut origins);
    Ok(Some(ProjectLayer {
        path: path.to_path_buf(),
        value,
        origins,
        gated,
    }))
}

/// Drop every gated key from a project layer: whole plugin/built-in blocks,
/// and only `extra_body` under a provider.
pub(super) fn strip_gated(layer: &mut ProjectLayer) {
    let Some(root) = layer.value.as_object_mut() else {
        return;
    };
    let mut roots: Vec<String> = Vec::new();
    let mut provider_fields: Vec<(String, String)> = Vec::new();
    for path in &layer.gated {
        match path.as_slice() {
            [root_key, name, field] if root_key == "providers" => {
                let field = (name.clone(), field.clone());
                if !provider_fields.contains(&field) {
                    provider_fields.push(field);
                }
            }
            [id, ..] => {
                if !roots.contains(id) {
                    roots.push(id.clone());
                }
            }
            [] => {}
        }
    }
    for (name, field) in provider_fields {
        if let Some(providers) = root.get_mut("providers").and_then(Value::as_object_mut)
            && let Some(provider) = providers.get_mut(&name).and_then(Value::as_object_mut)
        {
            provider.remove(&field);
            if provider.is_empty() {
                providers.remove(&name);
            }
        }
        remove_origins(&mut layer.origins, &["providers".to_owned(), name, field]);
    }
    if root
        .get("providers")
        .and_then(Value::as_object)
        .is_some_and(serde_json::Map::is_empty)
    {
        root.remove("providers");
    }
    for id in roots {
        root.remove(&id);
        remove_origins(&mut layer.origins, std::slice::from_ref(&id));
    }
}

/// Read and parse one JSONC file whose top level is an object. A file that does
/// not exist is `None`, and a comments-only file is an empty object.
pub(super) fn parse_file(path: &Path) -> Result<Option<Value>, ConfigError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(ConfigError::file(
                path,
                format!("could not be read: {error}"),
                "check the file's permissions",
            ));
        }
    };
    let parsed = parse_jsonc(&text).map_err(|error| {
        ConfigError::file(
            path,
            format!("is not valid JSONC: {error}"),
            "fix the syntax at the line and column above",
        )
    })?;
    let value = parsed.unwrap_or_else(|| Value::Object(Map::new()));
    if !value.is_object() {
        return Err(ConfigError::file(
            path,
            "must hold a JSON object at the top level",
            "wrap the settings in `{ }`",
        ));
    }
    Ok(Some(value))
}

/// Result of editing one plugin's `disabled` key in the user config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigEdit {
    /// The user config file the edit targeted.
    pub path: PathBuf,
    /// Whether the file content changed.
    pub changed: bool,
}

/// Set or clear `<id>.disabled` in the user config file, preserving everything
/// else in it. Missing files and directories are created privately.
///
/// Concurrent edits take turns on a lock beside the file, as trust store writes
/// do, so neither rewrites the file from a copy the other has since replaced.
pub(super) fn set_plugin_disabled(
    path: &Path,
    id: &str,
    disabled: bool,
) -> Result<ConfigEdit, ConfigError> {
    set_plugin_disabled_if(path, id, disabled, || Ok(()))
}

/// [`set_plugin_disabled`], refusing when `check` does.
///
/// `check` runs while the lock is held whenever there is an edit to make, so what
/// it reads from the file is what the edit changes: two edits that are each
/// acceptable alone cannot both pass and then combine.
pub(super) fn set_plugin_disabled_if<E: From<ConfigError>>(
    path: &Path,
    id: &str,
    disabled: bool,
    check: impl FnOnce() -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    locked_edit(path, None, check, || plugin_edit(path, id, disabled))
}

/// Run `compute` and write what it returns, under the lock the file is edited under.
///
/// `compute` is asked once before locking, so an edit with nothing to do creates
/// nothing, and again under the lock, so the answer is made from the file as it is
/// then. `lock_dir` keeps the lock file out of the directory of a file that is not
/// the user's, such as a project file that is checked in.
fn locked_edit<E: From<ConfigError>>(
    path: &Path,
    lock_dir: Option<&Path>,
    check: impl FnOnce() -> Result<(), E>,
    compute: impl Fn() -> Result<Option<String>, ConfigError>,
) -> Result<ConfigEdit, E> {
    let unchanged = || ConfigEdit {
        path: path.to_path_buf(),
        changed: false,
    };
    // Asked before locking so that an edit with nothing to do creates nothing.
    if compute()?.is_none() {
        check()?;
        return Ok(unchanged());
    }
    let target = link_target(path).map_err(|error| {
        ConfigError::file(
            path,
            format!("could not be written: its link could not be followed: {error}"),
            "check where the link points",
        )
    })?;
    let _lock = lock_config(&target, lock_dir)?;
    check()?;
    let Some(updated) = compute()? else {
        return Ok(unchanged());
    };
    write_atomic(&target, &updated)?;
    Ok(ConfigEdit {
        path: path.to_path_buf(),
        changed: true,
    })
}

/// What a plugin-settings edit does at the end of its key path.
pub(super) enum Change {
    /// Store the value, replacing what is there.
    Set(Value),
    /// Delete the key.
    Remove,
}

/// Set or remove the value at `keys` (plugin id first) in the config file at
/// `path`, preserving everything else in it. A missing file is created by a set and
/// left absent by a remove.
///
/// Edits take turns on a lock as [`set_plugin_disabled`] does; `lock_dir` names where
/// the lock file lives when it should not sit beside `path`.
pub(super) fn edit_setting(
    path: &Path,
    lock_dir: Option<&Path>,
    keys: &[String],
    change: &Change,
) -> Result<ConfigEdit, ConfigError> {
    let creates = matches!(change, Change::Set(_));
    locked_edit(
        path,
        lock_dir,
        || Ok(()),
        || file_edit(path, creates, |text| edit_keys(text, keys, change)),
    )
}

/// What the file should hold, or `None` when the edit changes nothing.
fn plugin_edit(path: &Path, id: &str, disabled: bool) -> Result<Option<String>, ConfigError> {
    file_edit(path, disabled, |text| {
        edit_plugin_disabled(text, id, disabled)
    })
}

/// Read `path` (an absent file reads as an empty object), apply `edit` to its text,
/// and return the result when it differs. A file that did not exist stays absent
/// unless `creates`.
fn file_edit(
    path: &Path,
    creates: bool,
    edit: impl FnOnce(&str) -> Result<String, (String, String)>,
) -> Result<Option<String>, ConfigError> {
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => {
            return Err(ConfigError::file(
                path,
                format!("could not be read: {error}"),
                "check the file's permissions",
            ));
        }
    };
    let text = existing.clone().unwrap_or_else(|| "{}".to_owned());
    let updated = edit(&text).map_err(|(problem, hint)| ConfigError::file(path, problem, hint))?;
    let changed = updated != text && (existing.is_some() || creates);
    Ok(changed.then_some(updated))
}

/// Hold the exclusive lock for `target` until the returned guard drops.
///
/// The lock file sits beside `target` unless `lock_dir` says otherwise, in which case
/// it is named for a digest of the target's path.
pub(super) fn lock_config(
    target: &Path,
    lock_dir: Option<&Path>,
) -> Result<Flock<std::fs::File>, ConfigError> {
    let failed = |error: std::io::Error| {
        ConfigError::file(
            target,
            format!("could not be written: its lock could not be taken: {error}"),
            "check that its directory is writable by you",
        )
    };
    let lock_path = match lock_dir {
        Some(dir) => {
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(target.as_os_str().as_encoded_bytes());
            let name = digest.iter().fold(String::new(), |mut name, byte| {
                name.push_str(&format!("{byte:02x}"));
                name
            });
            dir.join(format!("{name}.lock"))
        }
        None => {
            let mut name = target.file_name().unwrap_or_default().to_owned();
            name.push(".lock");
            target.with_file_name(name)
        }
    };
    if let Some(parent) = lock_path.parent() {
        create_private_dirs(parent).map_err(failed)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let file = options.open(lock_path).map_err(failed)?;
    Flock::lock(file, FlockArg::LockExclusive).map_err(|(_, errno)| failed(errno.into()))
}

/// The file a write to `path` has to replace.
///
/// A rename over a symlink swaps the link itself for a regular file, which
/// detaches a config kept elsewhere, so links are followed first. The end of the
/// chain need not exist yet. `canonicalize` cannot answer for that case.
pub(super) fn link_target(path: &Path) -> std::io::Result<PathBuf> {
    // The kernel's own bound on a chain of links.
    const MAX_LINKS: usize = 40;
    let mut target = path.to_path_buf();
    for _ in 0..MAX_LINKS {
        match std::fs::read_link(&target) {
            Ok(next) => target = target.parent().unwrap_or(Path::new("")).join(next),
            // Not a link, or nothing there: this is the file to write.
            Err(error) if matches!(error.kind(), ErrorKind::InvalidInput | ErrorKind::NotFound) => {
                return Ok(target);
            }
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::other("too many levels of symbolic links"))
}

fn edit_plugin_disabled(text: &str, id: &str, disabled: bool) -> Result<String, (String, String)> {
    let (bom, body) = match text.strip_prefix('\u{feff}') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let options = strict_options();
    let parsed = parse_to_ast(body, &CollectOptions::default(), &options).map_err(|error| {
        (
            format!("is not valid JSONC: {error}"),
            "fix the syntax in the user config".to_owned(),
        )
    })?;
    let Some(value) = parsed.value else {
        return if disabled {
            let prefix = if bom { "\u{feff}" } else { "" };
            let body_without_bom = body;
            let separator = if body_without_bom.is_empty() || body_without_bom.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            Ok(format!(
                "{prefix}{body_without_bom}{separator}{{\n  \"{}\": {{\n    \"disabled\": true\n  }}\n}}\n",
                id
            ))
        } else {
            Ok(text.to_owned())
        };
    };
    let root = value.as_object().ok_or_else(|| {
        (
            "must hold a JSON object at the top level".to_owned(),
            "wrap the settings in `{ }`".to_owned(),
        )
    })?;
    let updated = edit_plugin_object(body, root, id, disabled)?;
    Ok(if bom {
        format!("\u{feff}{updated}")
    } else {
        updated
    })
}

fn edit_plugin_object(
    text: &str,
    root: &jsonc_parser::ast::Object<'_>,
    id: &str,
    disabled: bool,
) -> Result<String, (String, String)> {
    let plugin_prop = last_property(root, id);
    let Some(plugin_prop) = plugin_prop else {
        if !disabled {
            return Ok(text.to_owned());
        }
        let multiline = format!("\"{}\": {{\n  \"disabled\": true\n}}", id);
        let inline = format!("\"{}\": {{ \"disabled\": true }}", id);
        return Ok(insert_object_entry(text, root, &multiline, &inline));
    };
    let Some(plugin) = plugin_prop.value.as_object() else {
        return Err((
            format!("`{id}` in the user config is not an object"),
            format!("set `{id}` to an object before changing its disabled state"),
        ));
    };
    let disabled_prop = last_property(plugin, "disabled");
    match (disabled_prop, disabled) {
        (Some(prop), true) => {
            if matches!(&prop.value, AstValue::BooleanLit(lit) if lit.value) {
                return Ok(text.to_owned());
            }
            let mut out = text.to_owned();
            out.replace_range(prop.value.range().start..prop.value.range().end, "true");
            Ok(out)
        }
        (None, true) => Ok(insert_object_entry(
            text,
            plugin,
            "\"disabled\": true",
            "\"disabled\": true",
        )),
        (Some(_), false) => Ok(remove_properties(
            text,
            plugin
                .properties
                .iter()
                .filter(|candidate| candidate.name.as_str() == "disabled")
                .collect(),
        )),
        (None, false) => Ok(text.to_owned()),
    }
}

/// The text of a config file after `change` is made at `keys`.
///
/// Edits only the bytes they touch, so comments and formatting elsewhere survive.
/// Objects along the path that do not exist are created.
fn edit_keys(text: &str, keys: &[String], change: &Change) -> Result<String, (String, String)> {
    let (bom, body) = match text.strip_prefix('\u{feff}') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let parsed =
        parse_to_ast(body, &CollectOptions::default(), &strict_options()).map_err(|error| {
            (
                format!("is not valid JSONC: {error}"),
                "fix the syntax in the config file".to_owned(),
            )
        })?;
    let prefix = if bom { "\u{feff}" } else { "" };
    let Some(value) = parsed.value else {
        return Ok(match change {
            Change::Remove => text.to_owned(),
            Change::Set(value) => {
                let separator = if body.is_empty() || body.ends_with('\n') {
                    ""
                } else {
                    "\n"
                };
                format!("{prefix}{body}{separator}{}\n", pretty(&nest(keys, value)))
            }
        });
    };
    let root = value.as_object().ok_or_else(|| {
        (
            "must hold a JSON object at the top level".to_owned(),
            "wrap the settings in `{ }`".to_owned(),
        )
    })?;
    // A file that is only `{}` is one this edit is creating, so it gets a document
    // laid out for reading rather than a one-line object.
    if let Change::Set(value) = change
        && root.properties.is_empty()
        && body.trim() == "{}"
    {
        return Ok(format!("{prefix}{}\n", pretty(&nest(keys, value))));
    }
    let updated = edit_in_object(body, root, keys, change)?;
    Ok(format!("{prefix}{updated}"))
}

fn edit_in_object(
    text: &str,
    object: &jsonc_parser::ast::Object<'_>,
    keys: &[String],
    change: &Change,
) -> Result<String, (String, String)> {
    let (first, rest) = keys.split_first().expect("a key path is never empty");
    let prop = last_property(object, first);
    let Some(prop) = prop else {
        return Ok(match change {
            Change::Remove => text.to_owned(),
            Change::Set(value) => {
                let inner = nest(rest, value);
                let key = Value::String(first.clone());
                insert_object_entry(
                    text,
                    object,
                    &format!("{key}: {}", pretty(&inner)),
                    &format!("{key}: {inner}"),
                )
            }
        });
    };
    if rest.is_empty() {
        return Ok(match change {
            Change::Remove => remove_properties(
                text,
                object
                    .properties
                    .iter()
                    .filter(|candidate| candidate.name.as_str() == first)
                    .collect(),
            ),
            Change::Set(value) => {
                let line_start = text[..prop.range.start].rfind('\n').map_or(0, |at| at + 1);
                let indent: String = text[line_start..]
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect();
                let rendered = pretty(value).replace('\n', &format!("\n{indent}"));
                let range = prop.value.range();
                let mut out = text.to_owned();
                out.replace_range(range.start..range.end, &rendered);
                out
            }
        });
    }
    let Some(child) = prop.value.as_object() else {
        return Err((
            format!("`{first}` is not an object"),
            format!("make `{first}` an object before changing what is inside it"),
        ));
    };
    edit_in_object(text, child, rest, change)
}

/// `value` wrapped in one object per key, outermost first.
fn nest(keys: &[String], value: &Value) -> Value {
    keys.iter().rev().fold(value.clone(), |inner, key| {
        let mut object = Map::new();
        object.insert(key.clone(), inner);
        Value::Object(object)
    })
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).expect("a JSON value serializes")
}

fn has_comma_outside_comments(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b',' => return true,
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                index += 2;
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
                {
                    index += 1;
                }
                index = (index + 2).min(bytes.len());
            }
            _ => index += 1,
        }
    }
    false
}

fn skip_trivia_forward(text: &str, mut index: usize) -> usize {
    let bytes = text.as_bytes();
    while index < bytes.len() {
        match bytes[index] {
            b' ' | b'\t' | b'\r' | b'\n' => index += 1,
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                index += 2;
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
                {
                    index += 1;
                }
                index = (index + 2).min(bytes.len());
            }
            _ => break,
        }
    }
    index
}

fn insert_object_entry(
    text: &str,
    object: &jsonc_parser::ast::Object<'_>,
    multiline: &str,
    inline: &str,
) -> String {
    let close = object.range.end.saturating_sub(1);
    let open = object.range.start;
    let last = object.properties.last();
    let comma_needed =
        last.is_some_and(|last| !has_comma_outside_comments(&text[last.range.end..close]));
    let line_start = text[..close].rfind('\n').map_or(0, |at| at + 1);
    let closing_alone = text[line_start..close].trim().is_empty() && line_start > open;
    if closing_alone {
        let indent: String = text[line_start..]
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let child_indent = format!("{indent}  ");
        let indented = multiline
            .lines()
            .map(|line| format!("{child_indent}{line}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut out = String::with_capacity(text.len() + indented.len() + 2);
        if let Some(last) = last {
            if comma_needed {
                out.push_str(&text[..last.range.end]);
                out.push(',');
                out.push_str(&text[last.range.end..line_start]);
            } else {
                out.push_str(&text[..line_start]);
            }
        } else {
            out.push_str(&text[..line_start]);
        }
        out.push_str(&indented);
        out.push('\n');
        out.push_str(&text[line_start..]);
        return out;
    }
    let Some(last) = last else {
        let inner = &text[open + 1..close];
        if inner.trim().is_empty() {
            return format!("{}{{ {} }}{}", &text[..open], inline, &text[close + 1..]);
        }
        let base = text[..close].trim_end();
        return format!("{base} {inline} {}", &text[close..]);
    };
    let tail = &text[last.range.end..close];
    if tail.trim().is_empty() {
        return format!(
            "{}{} {} {}",
            &text[..last.range.end],
            if comma_needed { "," } else { "" },
            inline,
            &text[close..]
        );
    }
    let mut out = String::with_capacity(text.len() + inline.len() + 2);
    out.push_str(&text[..last.range.end]);
    if comma_needed {
        out.push(',');
    }
    out.push_str(tail);
    if !tail.ends_with(char::is_whitespace) {
        out.push(' ');
    }
    out.push_str(inline);
    out.push(' ');
    out.push_str(&text[close..]);
    out
}

fn last_property<'a, 'b>(
    object: &'b jsonc_parser::ast::Object<'a>,
    name: &str,
) -> Option<&'b ObjectProp<'a>> {
    object
        .properties
        .iter()
        .rev()
        .find(|prop| prop.name.as_str() == name)
}

fn remove_properties(text: &str, props: Vec<&ObjectProp<'_>>) -> String {
    let mut out = text.to_owned();
    for prop in props.into_iter().rev() {
        out = remove_property(&out, prop);
    }
    out
}

fn remove_property(text: &str, prop: &ObjectProp<'_>) -> String {
    let start = prop.range.start;
    let end = prop.range.end;
    let bytes = text.as_bytes();
    let after = skip_trivia_forward(text, end);
    let has_trailing_comma = bytes.get(after) == Some(&b',');
    let line_start = text[..start].rfind('\n').map_or(0, |at| at + 1);
    let line_end = text[end..].find('\n').map_or(text.len(), |at| end + at + 1);
    let alone_before = text[line_start..start].trim().is_empty();
    let mut previous = start;
    while previous > 0 && matches!(bytes[previous - 1], b' ' | b'\t' | b'\r' | b'\n') {
        previous -= 1;
    }
    let preceding_comma = (previous > 0 && bytes[previous - 1] == b',').then_some(previous - 1);

    if has_trailing_comma {
        let only_whitespace_before_comma = text[end..after].trim().is_empty();
        if only_whitespace_before_comma {
            let remove_to = after + 1;
            // A comma on a later line is past `line_end`, so there is no whole
            // line to take: only the property and its comma go.
            if alone_before
                && text
                    .get(remove_to..line_end)
                    .is_some_and(|rest| rest.trim().is_empty())
            {
                return format!("{}{}", &text[..line_start], &text[line_end..]);
            }
            return format!("{}{}", &text[..start], &text[remove_to..]);
        }
        let mut out = String::with_capacity(text.len());
        out.push_str(&text[..start]);
        out.push_str(&text[end..after]);
        out.push_str(&text[after + 1..]);
        return out;
    }

    let suffix_empty = text[end..line_end].trim().is_empty();
    if alone_before && suffix_empty {
        return if let Some(comma) = preceding_comma {
            format!(
                "{}{}{}",
                &text[..comma],
                &text[comma + 1..line_start],
                &text[line_end..]
            )
        } else {
            format!("{}{}", &text[..line_start], &text[line_end..])
        };
    }
    if let Some(comma) = preceding_comma {
        let mut out = String::with_capacity(text.len());
        out.push_str(&text[..comma]);
        out.push_str(&text[comma + 1..start]);
        out.push_str(&text[end..]);
        return out;
    }
    format!("{}{}", &text[..start], &text[end..])
}

pub(super) fn write_atomic(path: &Path, content: &str) -> Result<(), ConfigError> {
    let parent = path.parent().ok_or_else(|| {
        ConfigError::file(
            path,
            "has no parent directory",
            "set SERVO_CONFIG to a file path",
        )
    })?;
    create_private_dirs(parent).map_err(|error| {
        ConfigError::file(
            path,
            format!("could not create its directory: {error}"),
            "check the directory's permissions",
        )
    })?;
    let permissions = std::fs::metadata(path).ok().map(|meta| meta.permissions());
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config.json");
    let temp = parent.join(format!(
        ".{file_name}.servo-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
    ));
    let write = || -> std::io::Result<()> {
        use std::io::Write;
        #[cfg(unix)]
        let options = {
            use std::os::unix::fs::OpenOptionsExt;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true).mode(0o600);
            options
        };
        #[cfg(not(unix))]
        let options = {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            options
        };
        let mut file = options.open(&temp)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        if let Some(permissions) = permissions {
            std::fs::set_permissions(&temp, permissions)?;
        }
        std::fs::rename(&temp, path)?;
        Ok(())
    };
    if let Err(error) = write() {
        let _ = std::fs::remove_file(&temp);
        return Err(ConfigError::file(
            path,
            format!("could not be written: {error}"),
            "check the file's permissions and free space",
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn create_private_dirs(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let mut missing = Vec::new();
    let mut current = Some(dir);
    while let Some(path) = current {
        if path.as_os_str().is_empty() || path.exists() {
            break;
        }
        missing.push(path.to_path_buf());
        current = path.parent();
    }
    for path in missing.into_iter().rev() {
        match std::fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn create_private_dirs(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

fn remove_origins(origins: &mut Origins, prefix: &[String]) {
    origins.retain(|path, _| path.len() < prefix.len() || path[..prefix.len()] != *prefix);
}

fn copy_origins(layer: &Origins, prefix: &[String], into: &mut Origins, base: &mut KeyPath) {
    for (path, origin) in layer {
        if path.len() >= prefix.len() && path[..prefix.len()] == *prefix {
            base.clear();
            base.extend(prefix.iter().cloned());
            base.extend(path[prefix.len()..].iter().cloned());
            into.insert(base.clone(), origin.clone());
        }
    }
}

fn merge_at(
    base: &mut Value,
    layer: Value,
    origins: &mut Origins,
    layer_origins: &Origins,
    prefix: &[String],
) {
    match (base, layer) {
        (Value::Object(base), Value::Object(layer)) => {
            for (key, value) in layer {
                let mut path = prefix.to_vec();
                path.push(key.clone());
                match base.get_mut(&key) {
                    Some(existing) if existing.is_object() && value.is_object() => {
                        merge_at(existing, value, origins, layer_origins, &path);
                    }
                    Some(existing) => {
                        remove_origins(origins, &path);
                        *existing = value;
                        let mut scratch = Vec::new();
                        copy_origins(layer_origins, &path, origins, &mut scratch);
                    }
                    None => {
                        let mut scratch = Vec::new();
                        copy_origins(layer_origins, &path, origins, &mut scratch);
                        base.insert(key, value);
                    }
                }
            }
        }
        (base, layer) => {
            remove_origins(origins, prefix);
            *base = layer;
            let mut scratch = Vec::new();
            copy_origins(layer_origins, prefix, origins, &mut scratch);
        }
    }
}

/// Merge `layer` into `base`: objects merge key by key, everything else replaces.
///
/// Replacing rather than appending is what makes a nearer file able to shrink an
/// array such as `bash.env_strip` instead of only extending it.
#[cfg(test)]
pub(super) fn merge(base: &mut Value, layer: Value) {
    match (base, layer) {
        (Value::Object(base), Value::Object(layer)) => {
            for (key, value) in layer {
                match base.get_mut(&key) {
                    Some(existing) => merge(existing, value),
                    None => {
                        base.insert(key, value);
                    }
                }
            }
        }
        (base, layer) => *base = layer,
    }
}

/// [`merge`], also maintaining each key's winning source and each object block's
/// first origin.
pub(super) fn merge_origins(
    base: &mut Value,
    layer: Value,
    origins: &mut Origins,
    layer_origins: &Origins,
) {
    merge_at(base, layer, origins, layer_origins, &[]);
}

#[cfg(test)]
mod tests;
