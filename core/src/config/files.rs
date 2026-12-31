//! Finding, reading, and merging the files that make up the config layers.

use std::collections::BTreeMap;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use jsonc_parser::common::Ranged;
use jsonc_parser::{CollectOptions, JsonValue, ParseOptions, parse_to_ast, parse_to_value};
use nix::fcntl::Flock;
use serde_json::{Map, Number, Value};
use servo_agent_sdk::{LOCK_SUFFIX, lock_beside};

use super::error::ConfigError;
use super::schema;
use crate::durable::{LOCK_HELD_HINT, LOCK_PATIENCE, lock_exclusive};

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

/// The user config that tools share: `~/.agents/servo.json`, which neither `SERVO_HOME`
/// nor `SERVO_CONFIG` moves.
pub(super) fn shared_config_path(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    env.get("HOME")
        .filter(|home| !home.is_empty())
        .map(|home| Path::new(home).join(servo_agent_sdk::SHARED_CONFIG_FILE))
}

/// The directory servo keeps its own state in: sessions, and the default config.
///
/// `SERVO_HOME` replaces it; an empty value counts as unset, as it does for the
/// config path, so the two never disagree about which home is in use.
pub(crate) fn servo_home(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    let value = |name: &str| env.get(name).map(String::as_str).filter(|v| !v.is_empty());
    if let Some(home) = value("SERVO_HOME") {
        return Some(PathBuf::from(home));
    }
    value("HOME").map(|home| PathBuf::from(home).join(".servo"))
}

/// What tells one version of a file from the next: a catalogue refresh renames a
/// new file into place, which a coarse clock can stamp like the old one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct FileStamp {
    modified: SystemTime,
    len: u64,
    inode: u64,
}

impl FileStamp {
    pub(super) fn of(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        #[cfg(unix)]
        let inode = std::os::unix::fs::MetadataExt::ino(&metadata);
        #[cfg(not(unix))]
        let inode = 0;
        Some(Self {
            modified: metadata.modified().ok()?,
            len: metadata.len(),
            inode,
        })
    }
}

/// Write a cache file under the servo home, replacing any earlier one in one rename.
///
/// # Errors
///
/// The I/O error that stopped it; the old file is then left as it was.
pub(super) fn replace_cache(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Every save writes a file of its own, so sessions saving at once cannot
    // rename each other's half-written or already-renamed temp file.
    static SAVES: AtomicU64 = AtomicU64::new(0);
    let temporary = path.with_extension(format!(
        "json.{}.{}.tmp",
        std::process::id(),
        SAVES.fetch_add(1, Ordering::Relaxed)
    ));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .and_then(|mut file| file.write_all(contents))
        .and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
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

/// Parse JSON that can have comments and trailing commas, as the config files can. `None` is a
/// text with no value in it.
pub fn parse_jsonc(text: &str) -> Result<Option<Value>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let options = strict_options();
    let value = parse_to_value(text, &options).map_err(|error| error.to_string())?;
    value.map(convert).transpose()
}

fn convert(value: JsonValue<'_>) -> Result<Value, String> {
    Ok(match value {
        JsonValue::String(text) => Value::String(text.into_owned()),
        JsonValue::Number(text) => Value::Number(
            Number::from_str(text).map_err(|error| format!("invalid number {text}: {error}"))?,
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
            // What is listed from a config, such as its rules, is listed by name.
            map.sort_keys();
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
    super::experimental::refuse_unreleased(&value, path)?;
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
    /// Whether it is the user config that tools share.
    pub(super) shared: bool,
    pub(super) path: PathBuf,
    pub(super) value: Value,
    /// What set each key, which tells one under `experimental` from one at the root.
    pub(super) origins: Origins,
}

/// A parsed project layer whose trust-gated keys have not been accepted yet.
pub(super) struct ProjectLayer {
    pub(super) path: PathBuf,
    pub(super) value: Value,
    pub(super) origins: Origins,
    pub(super) gated: Vec<KeyPath>,
    /// The text it was read as. `None` when it stands in for the file, as the text of an
    /// edit that is not written yet does.
    pub(super) text: Option<String>,
}

/// Parse and security-check a project layer, recording which plugin/built-in
/// keys wait for the project-trust decision.
pub(super) fn read_project_layer(path: &Path) -> Result<Option<ProjectLayer>, ConfigError> {
    let Some(text) = read_file(path)? else {
        return Ok(None);
    };
    let mut layer = checked_layer(path, parse_settings(path, &text)?)?;
    layer.text = Some(text);
    Ok(Some(layer))
}

/// [`read_project_layer`] of a file at `path` that holds `text`.
pub(super) fn project_layer(path: &Path, text: &str) -> Result<Option<ProjectLayer>, ConfigError> {
    checked_layer(path, parse_settings(path, text)?).map(Some)
}

fn checked_layer(path: &Path, value: Value) -> Result<ProjectLayer, ConfigError> {
    super::experimental::refuse_unreleased(&value, path)?;
    let gated = schema::scan_project(&value, path)?;
    let mut origins = Origins::new();
    collect_origins(&value, &mut Vec::new(), path, &mut origins);
    Ok(ProjectLayer {
        path: path.to_path_buf(),
        value,
        origins,
        gated,
        text: None,
    })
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
    read_file(path)?
        .map(|text| parse_settings(path, &text))
        .transpose()
}

fn read_file(path: &Path) -> Result<Option<String>, ConfigError> {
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

/// The settings that `text`, which is in the file at `path`, holds.
fn parse_settings(path: &Path, text: &str) -> Result<Value, ConfigError> {
    let parsed = parse_jsonc(text).map_err(|error| {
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
            "wrap the settings in { }",
        ));
    }
    Ok(value)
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
    /// Put the value at the end of the list that is there, or start one with it.
    Add(Value),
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
    edit_setting_if(path, lock_dir, keys, change, || Ok(()), |_| Ok(())).map(|(edit, _)| edit)
}

/// What an edit replaced in a file.
pub(super) struct Replaced {
    /// The text that was there, or `None` when there was no file.
    pub(super) old: Option<String>,
    pub(super) new: String,
}

/// [`edit_setting`], refusing when `check` does, which runs under the lock the edit is made
/// under, or when `accept` refuses what the file would hold. It also returns what a change
/// replaced.
pub(super) fn edit_setting_if(
    path: &Path,
    lock_dir: Option<&Path>,
    keys: &[String],
    change: &Change,
    check: impl FnOnce() -> Result<(), ConfigError>,
    accept: impl Fn(&str) -> Result<(), ConfigError>,
) -> Result<(ConfigEdit, Option<Replaced>), ConfigError> {
    let creates = matches!(change, Change::Set(_));
    let replaced = std::cell::RefCell::new(None);
    let edit = locked_edit(path, lock_dir, check, || {
        let existed = path.exists();
        let edited = file_edit(path, creates, |text| {
            let new = edit_keys(text, keys, change)?;
            replaced.replace(Some(Replaced {
                old: existed.then(|| text.to_owned()),
                new: new.clone(),
            }));
            Ok(new)
        })?;
        if let Some(new) = &edited {
            accept(new)?;
        }
        Ok(edited)
    })?;
    let replaced = replaced.into_inner().filter(|_| edit.changed);
    Ok((edit, replaced))
}

/// What the file at `path` holds, and what it would hold after `change`. `None` when that is
/// the same.
pub(super) fn edited(
    path: &Path,
    keys: &[String],
    change: &Change,
) -> Result<Option<(Option<String>, String)>, ConfigError> {
    let mut old = None;
    let existed = path.exists();
    let new = file_edit(path, !matches!(change, Change::Remove), |text| {
        old = existed.then(|| text.to_owned());
        edit_keys(text, keys, change)
    })?;
    Ok(new.map(|new| (old, new)))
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
    let text = existing
        .clone()
        .unwrap_or_else(|| super::NEW_CONFIG_FILE.to_owned());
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
    lock_config_within(target, lock_dir, LOCK_PATIENCE)
}

/// [`lock_config`], failing when the lock is not free within `limit`.
fn lock_config_within(
    target: &Path,
    lock_dir: Option<&Path>,
    limit: Duration,
) -> Result<Flock<std::fs::File>, ConfigError> {
    let lock_path = match lock_dir {
        Some(dir) => {
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(target.as_os_str().as_encoded_bytes());
            let name = digest.iter().fold(String::new(), |mut name, byte| {
                name.push_str(&format!("{byte:02x}"));
                name
            });
            dir.join(format!("{name}{LOCK_SUFFIX}"))
        }
        None => lock_beside(target),
    };
    let failed = |error: std::io::Error| {
        let hint = match error.kind() {
            ErrorKind::TimedOut => LOCK_HELD_HINT,
            _ => "check that its directory is writable by you",
        };
        ConfigError::file(
            target,
            format!(
                "could not be written: its lock {} could not be taken: {error}",
                lock_path.display()
            ),
            hint,
        )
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
    let file = options.open(&lock_path).map_err(failed)?;
    lock_exclusive(file, limit).map_err(failed)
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
    let settings = editable(text, "fix the syntax in the user config")?;
    let plugin = settings.as_ref().and_then(|settings| settings.get(id));
    if plugin.is_some_and(|plugin| !plugin.is_object()) {
        return Err((
            format!("{id} in the user config is not an object"),
            format!("set {id} to an object before changing its disabled state"),
        ));
    }
    let keys = [id.to_owned(), "disabled".to_owned()];
    let change = if disabled {
        Change::Set(Value::Bool(true))
    } else if settings.is_some_and(|settings| {
        settings[super::experimental::ROOT][id]["disabled"] == Value::Bool(true)
    }) {
        // Removing the key would leave the one under `experimental` in force.
        Change::Set(Value::Bool(false))
    } else {
        Change::Remove
    };
    edit_keys(text, &keys, &change)
}

/// The settings `text` holds, `None` for a file with no value at all, refused
/// when it is not JSONC or its top level is not an object.
fn editable(text: &str, syntax_hint: &str) -> Result<Option<Value>, (String, String)> {
    let settings = parse_jsonc(text).map_err(|error| {
        (
            format!("is not valid JSONC: {error}"),
            syntax_hint.to_owned(),
        )
    })?;
    if settings.as_ref().is_some_and(|value| !value.is_object()) {
        return Err((
            "must hold a JSON object at the top level".to_owned(),
            "wrap the settings in { }".to_owned(),
        ));
    }
    Ok(settings)
}

/// The text of a config file after `change` is made at `keys`.
///
/// Edits only the bytes they touch, through the same CST editor as a config key
/// write, so comments and formatting elsewhere survive. Objects along the path
/// that do not exist are created.
fn edit_keys(text: &str, keys: &[String], change: &Change) -> Result<String, (String, String)> {
    let settings = editable(text, "fix the syntax in the config file")?;
    let mut held = settings.as_ref();
    for (depth, key) in keys.iter().enumerate() {
        held = held.and_then(|value| value.get(key));
        let entered = depth + 1 < keys.len();
        if entered && held.is_some_and(|value| !value.is_object()) {
            return Err((
                format!("{key} is not an object"),
                format!("make {key} an object before changing what is inside it"),
            ));
        }
    }
    let started;
    let value = match change {
        Change::Add(value) => match held {
            None => {
                started = Value::from(vec![value.clone()]);
                &started
            }
            Some(Value::Array(there)) if there.contains(value) => return Ok(text.to_owned()),
            Some(Value::Array(_)) => return super::write::add_to_list(text, keys, value),
            Some(_) => {
                let list = super::keys::display(keys);
                return Err((
                    format!("{list} is not a list"),
                    format!("make {list} a list"),
                ));
            }
        },
        Change::Remove if held.is_none() => return Ok(text.to_owned()),
        Change::Set(value) if held == Some(value) => return Ok(text.to_owned()),
        Change::Remove => {
            return super::write::edit_text(&keep_trailing_comments(text, keys), keys, None);
        }
        Change::Set(value) => value,
    };
    // A file with nothing in it but comments or `{}` is one this edit is
    // creating, so it gets a document laid out for reading.
    let (prefix, body) = match text.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", text),
    };
    if settings.is_none() {
        let separator = if body.is_empty() || body.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        return Ok(format!(
            "{prefix}{body}{separator}{}\n",
            pretty(&nest(keys, value))
        ));
    }
    if body.trim() == "{}" {
        return Ok(format!("{prefix}{}\n", pretty(&nest(keys, value))));
    }
    super::write::edit_text(text, keys, Some(value))
}

/// What follows a value on its line: how many bytes of it are spaces, its comma,
/// and comments, whether there is a comma, and the comments.
fn rest_of_line(text: &str) -> (usize, bool, Vec<&str>) {
    let (mut at, mut comma, mut comments) = (0, false, Vec::new());
    loop {
        let rest = text[at..].trim_start_matches([' ', '\t']);
        let start = text.len() - rest.len();
        let taken = if rest.starts_with(',') && !comma {
            comma = true;
            1
        } else if rest.starts_with("//") {
            let line = rest.find(['\r', '\n']).unwrap_or(rest.len());
            comments.push(&rest[..line]);
            line
        } else if rest.starts_with("/*") {
            let block = rest.find("*/").map_or(rest.len(), |end| end + 2);
            comments.push(&rest[..block]);
            block
        } else {
            return (at, comma, comments);
        };
        at = start + taken;
    }
}

/// `text` with any comment that trails a property at `keys` moved to a line of
/// its own. The CST editor takes a removed property's whole line, and a comment a
/// person wrote there would go with it.
fn keep_trailing_comments(text: &str, keys: &[String]) -> String {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let bom = &text[..text.len() - body.len()];
    let parsed = parse_to_ast(body, &CollectOptions::default(), &strict_options());
    let (Ok(parsed), Some((last, parents))) = (parsed, keys.split_last()) else {
        return text.to_owned();
    };
    let mut object = parsed.value.as_ref().and_then(|value| value.as_object());
    for key in parents {
        object = object
            .and_then(|object| {
                let mut properties = object.properties.iter().rev();
                properties.find(|prop| prop.name.as_str() == key)
            })
            .and_then(|prop| prop.value.as_object());
    }
    let newline = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = body.to_owned();
    // Last first, so an earlier property's offsets still name the same bytes.
    for prop in object
        .into_iter()
        .flat_map(|object| object.properties.iter().rev())
        .filter(|prop| prop.name.as_str() == last)
    {
        let (end, comma, comments) = rest_of_line(&body[prop.end()..]);
        if !comments.is_empty() {
            let line = body[..prop.start()].rfind('\n').map_or(0, |at| at + 1);
            let indent: String = body[line..]
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect();
            let comma = if comma { "," } else { "" };
            out.replace_range(
                prop.end()..prop.end() + end,
                &format!("{comma}{newline}{indent}{}", comments.join(" ")),
            );
        }
    }
    format!("{bom}{out}")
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
            base.sort_keys();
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
