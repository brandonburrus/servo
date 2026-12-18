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
pub(super) const PROJECT_FILE: &str = ".servo.json";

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
#[allow(dead_code)]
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

/// Drop every gated plugin/built-in block from a project layer.
pub(super) fn strip_gated(layer: &mut ProjectLayer) {
    let Some(root) = layer.value.as_object_mut() else {
        return;
    };
    let mut roots: Vec<String> = Vec::new();
    for path in &layer.gated {
        let Some(id) = path.first() else {
            continue;
        };
        if !roots.contains(id) {
            roots.push(id.clone());
        }
    }
    for id in roots {
        root.remove(&id);
        remove_origins(&mut layer.origins, std::slice::from_ref(&id));
    }
}

fn parse_file(path: &Path) -> Result<Option<Value>, ConfigError> {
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
    let unchanged = || ConfigEdit {
        path: path.to_path_buf(),
        changed: false,
    };
    // Asked before locking so that an edit with nothing to do creates nothing.
    if plugin_edit(path, id, disabled)?.is_none() {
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
    let _lock = lock_config(&target)?;
    check()?;
    let Some(updated) = plugin_edit(path, id, disabled)? else {
        return Ok(unchanged());
    };
    write_atomic(&target, &updated)?;
    Ok(ConfigEdit {
        path: path.to_path_buf(),
        changed: true,
    })
}

/// What the file should hold, or `None` when the edit changes nothing.
fn plugin_edit(path: &Path, id: &str, disabled: bool) -> Result<Option<String>, ConfigError> {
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
    let updated = edit_plugin_disabled(&text, id, disabled)
        .map_err(|(problem, hint)| ConfigError::file(path, problem, hint))?;
    // A file that did not exist stays absent when the edit only removed a key
    // that was already absent.
    let changed = updated != text && (existing.is_some() || disabled);
    Ok(changed.then_some(updated))
}

/// Hold the exclusive lock beside `target` until the returned guard drops.
pub(super) fn lock_config(target: &Path) -> Result<Flock<std::fs::File>, ConfigError> {
    let failed = |error: std::io::Error| {
        ConfigError::file(
            target,
            format!("could not be written: its lock could not be taken: {error}"),
            "check that its directory is writable by you",
        )
    };
    let mut name = target.file_name().unwrap_or_default().to_owned();
    name.push(".lock");
    if let Some(parent) = target.parent() {
        create_private_dirs(parent).map_err(failed)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let file = options.open(target.with_file_name(name)).map_err(failed)?;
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
    let plugin_prop = root.properties.iter().find(|prop| prop.name.as_str() == id);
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
    let disabled_prop = plugin
        .properties
        .iter()
        .find(|prop| prop.name.as_str() == "disabled");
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
        (Some(prop), false) => Ok(remove_property(text, prop)),
        (None, false) => Ok(text.to_owned()),
    }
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
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    /// A temporary directory holding `files`, with every parent created.
    fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        for (path, contents) in files {
            let path = dir.path().join(path);
            fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
            fs::write(&path, contents).expect("write");
        }
        dir
    }

    #[test]
    fn servo_config_replaces_the_whole_path() {
        assert_eq!(
            user_config_path(&env(&[
                ("SERVO_CONFIG", "/etc/servo.json"),
                ("SERVO_HOME", "/opt/servo"),
                ("HOME", "/home/u"),
            ])),
            Some(PathBuf::from("/etc/servo.json"))
        );
    }

    #[test]
    fn servo_home_replaces_the_default_directory() {
        assert_eq!(
            user_config_path(&env(&[("SERVO_HOME", "/opt/servo"), ("HOME", "/home/u")])),
            Some(PathBuf::from("/opt/servo/config.json"))
        );
        assert_eq!(
            user_config_path(&env(&[("HOME", "/home/u")])),
            Some(PathBuf::from("/home/u/.servo/config.json"))
        );
        assert_eq!(
            user_keybinds_path(&env(&[("HOME", "/home/u")])),
            Some(PathBuf::from("/home/u/.servo/keybinds.json"))
        );
        assert_eq!(
            user_themes_dir(&env(&[("SERVO_HOME", "/opt/servo"), ("HOME", "/home/u")])),
            Some(PathBuf::from("/opt/servo/themes"))
        );
    }

    #[test]
    fn an_empty_variable_counts_as_unset() {
        assert_eq!(
            user_config_path(&env(&[("SERVO_CONFIG", ""), ("HOME", "/home/u")])),
            Some(PathBuf::from("/home/u/.servo/config.json"))
        );
        assert_eq!(user_config_path(&env(&[("SERVO_CONFIG", "")])), None);
    }

    #[test]
    fn project_files_are_ordered_root_down_to_cwd() {
        let dir = tree(&[
            (".git/HEAD", ""),
            (".servo.json", "{}"),
            ("sub/.servo.json", "{}"),
            ("sub/deeper/.servo.json", "{}"),
        ]);
        let cwd = dir.path().join("sub/deeper");
        assert_eq!(
            project_files(&cwd),
            vec![
                dir.path().join(".servo.json"),
                dir.path().join("sub/.servo.json"),
                cwd.join(".servo.json"),
            ]
        );
    }

    #[test]
    fn a_directory_without_a_file_is_skipped() {
        let dir = tree(&[(".git/HEAD", ""), ("sub/.servo.json", "{}")]);
        assert_eq!(
            project_files(&dir.path().join("sub")),
            vec![dir.path().join("sub/.servo.json")]
        );
    }

    #[test]
    fn a_worktree_git_file_still_marks_the_root() {
        let dir = tree(&[
            (".git", "gitdir: /elsewhere/.git/worktrees/x\n"),
            (".servo.json", "{}"),
            ("crate/.servo.json", "{}"),
        ]);
        assert_eq!(
            project_files(&dir.path().join("crate")),
            vec![
                dir.path().join(".servo.json"),
                dir.path().join("crate/.servo.json"),
            ]
        );
    }

    #[test]
    fn outside_a_repository_only_the_cwd_is_checked() {
        let dir = tree(&[(".servo.json", "{}"), ("sub/.servo.json", "{}")]);
        let cwd = dir.path().join("sub");
        let found = project_files(&cwd);
        assert_eq!(found, vec![cwd.join(".servo.json")]);
    }

    #[test]
    fn a_missing_layer_is_not_an_error() {
        let dir = tree(&[]);
        assert_eq!(
            read_layer(&dir.path().join("config.json"), false).expect("absent is fine"),
            None
        );
    }

    #[test]
    fn a_syntax_error_names_the_file_and_the_position() {
        let dir = tree(&[("config.json", "{ \"model\": }")]);
        let error = read_layer(&dir.path().join("config.json"), false).expect_err("bad json");
        assert!(
            error.problem().starts_with("is not valid JSONC"),
            "{}",
            error.problem()
        );
        assert!(error.problem().contains("line"), "{}", error.problem());
        assert_eq!(
            error.source(),
            Some(dir.path().join("config.json").to_string_lossy().as_ref())
        );
    }

    #[test]
    fn comments_and_trailing_commas_parse_as_jsonc() {
        let dir = tree(&[(
            "config.json",
            "\u{feff}{\n// a line comment\n\"model\": {\"default\": \"openai/gpt-5\"}, /* block */\n}\n",
        )]);
        let (value, origins) = read_layer(&dir.path().join("config.json"), false)
            .expect("jsonc")
            .expect("a layer");
        assert_eq!(value, json!({ "model": { "default": "openai/gpt-5" } }));
        assert_eq!(
            origins.get(&vec!["model".into(), "default".into()]),
            Some(&dir.path().join("config.json"))
        );
    }

    #[test]
    fn a_comments_only_layer_is_empty_settings() {
        let dir = tree(&[("config.json", "// nothing yet\n")]);
        let (value, _) = read_layer(&dir.path().join("config.json"), false)
            .expect("comment only")
            .expect("a layer");
        assert_eq!(value, json!({}));
    }

    #[test]
    fn loose_json5_extensions_are_refused() {
        for text in [
            "{model: 'x'}",
            "{\"a\": 0x10}",
            "{\"a\": .5}",
            "{\"a\": +1}",
        ] {
            assert!(parse_jsonc(text).is_err(), "accepted {text}");
        }
    }

    #[test]
    fn a_non_object_file_is_rejected() {
        let dir = tree(&[("config.json", "[1, 2]")]);
        let error = read_layer(&dir.path().join("config.json"), false).expect_err("an array");
        assert_eq!(error.problem(), "must hold a JSON object at the top level");
    }

    #[test]
    fn objects_merge_key_by_key_and_arrays_replace() {
        let mut base = json!({
            "model": "a",
            "providers": { "one": { "base_url": "u1", "api_key_env": "K1" } },
            "bash": { "env_strip": ["A", "B"] }
        });
        merge(
            &mut base,
            json!({
                "model": "b",
                "providers": { "one": { "api_key_env": "K2" }, "two": {} },
                "bash": { "env_strip": ["C"] }
            }),
        );
        assert_eq!(
            base,
            json!({
                "model": "b",
                "providers": {
                    "one": { "base_url": "u1", "api_key_env": "K2" },
                    "two": {}
                },
                "bash": { "env_strip": ["C"] }
            })
        );
    }

    #[test]
    fn provenance_keeps_the_first_block_origin_and_the_winning_leaf() {
        let mut base = json!({});
        let mut origins = Origins::new();
        let first = PathBuf::from("user.json");
        let mut layer_origins = Origins::new();
        let value =
            json!({ "providers": { "openai": { "base_url": "u", "headers": { "a": "1" } } } });
        collect_origins(&value, &mut Vec::new(), &first, &mut layer_origins);
        merge_origins(&mut base, value, &mut origins, &layer_origins);

        let second = PathBuf::from("project.json");
        let mut layer_origins = Origins::new();
        let value = json!({ "providers": { "openai": { "headers": ["replaced"] } } });
        collect_origins(&value, &mut Vec::new(), &second, &mut layer_origins);
        merge_origins(&mut base, value, &mut origins, &layer_origins);

        let provider = vec!["providers".into(), "openai".into()];
        assert_eq!(origins.get(&provider), Some(&first));
        assert_eq!(
            origins.get(&vec![
                "providers".into(),
                "openai".into(),
                "base_url".into()
            ]),
            Some(&first)
        );
        assert_eq!(
            origins.get(&vec!["providers".into(), "openai".into(), "headers".into()]),
            Some(&second)
        );
        assert_eq!(
            origins.get(&vec![
                "providers".into(),
                "openai".into(),
                "headers".into(),
                "a".into()
            ]),
            None
        );
    }

    #[test]
    fn a_file_that_cannot_be_read_says_which_file_it_was() {
        let dir = tree(&[("config.json", "{}")]);
        let path = dir.path().join("config.json");
        fs::remove_file(&path).expect("the file goes away");
        fs::create_dir(&path).expect("a directory takes its place");

        let error = read_layer(&path, false).expect_err("a directory is not a config file");
        assert!(
            error.problem().starts_with("could not be read"),
            "{}",
            error.problem()
        );
        assert_eq!(
            error.source(),
            Some(path.to_string_lossy().as_ref()),
            "the message names the file"
        );
    }

    fn edited(text: &str, id: &str, disabled: bool) -> String {
        edit_plugin_disabled(text, id, disabled).expect("the edit succeeds")
    }

    fn parse_text(text: &str) -> Value {
        let body = text.strip_prefix('\u{feff}').unwrap_or(text);
        parse_jsonc(body)
            .expect("the result is JSONC")
            .expect("a value")
    }

    #[test]
    fn disabling_adds_a_plugin_and_preserves_comments_and_trailing_commas() {
        let before = "{\n  // keep this\n  \"model\": { \"default\": \"x\" },\n}\n";
        let after = edited(before, "jobs", true);
        assert!(after.contains("// keep this"), "{after}");
        assert!(after.contains("\"jobs\""), "{after}");
        assert_eq!(
            parse_text(&after),
            json!({
                "model": { "default": "x" },
                "jobs": { "disabled": true }
            })
        );
    }

    #[test]
    fn disabling_adds_to_empty_inline_objects_and_comment_only_files() {
        assert_eq!(
            edited("{}", "jobs", true),
            "{ \"jobs\": { \"disabled\": true } }"
        );
        assert_eq!(
            edited("{\"a\":1}", "jobs", true),
            "{\"a\":1, \"jobs\": { \"disabled\": true } }"
        );
        let comment = "// nothing here yet\n";
        let after = edited(comment, "jobs", true);
        assert!(after.starts_with("// nothing here yet\n{\n"), "{after}");
        assert_eq!(parse_text(&after), json!({"jobs": {"disabled": true}}));
        // A file that is only a comment is left alone when nothing is added.
        assert_eq!(edited(comment, "jobs", false), comment);
    }

    #[test]
    fn the_editor_preserves_a_bom_and_keeps_the_file_valid() {
        let before = "\u{feff}{\n  \"model\": {}\n}\n";
        let after = edited(before, "jobs", true);
        assert!(after.starts_with('\u{feff}'), "{after:?}");
        assert_eq!(parse_text(&after)["jobs"]["disabled"], true);
        let removed = edited(&after, "jobs", false);
        assert!(removed.starts_with('\u{feff}'), "{removed:?}");
        assert_eq!(parse_text(&removed), json!({"model": {}, "jobs": {}}));
    }

    #[test]
    fn enabling_changes_false_to_true_or_inserts_into_the_plugin_object() {
        let before = "{\n  \"jobs\": {\n    \"disabled\": false, // temporary\n    \"hook_timeout_s\": 4\n  }\n}\n";
        let after = edited(before, "jobs", true);
        assert!(after.contains("// temporary"), "{after}");
        assert_eq!(parse_text(&after)["jobs"]["disabled"], true);
        assert_eq!(parse_text(&after)["jobs"]["hook_timeout_s"], 4);

        let inserted = edited(
            "{\n  \"jobs\": {\n    \"hook_timeout_s\": 4\n  }\n}\n",
            "jobs",
            true,
        );
        assert_eq!(parse_text(&inserted)["jobs"]["disabled"], true);
        assert_eq!(parse_text(&inserted)["jobs"]["hook_timeout_s"], 4);
        // Already disabled is not rewritten.
        let unchanged = "{\"jobs\":{\"disabled\":true}}";
        assert_eq!(edited(unchanged, "jobs", true), unchanged);
    }

    #[test]
    fn enabling_removes_only_the_disabled_key_and_its_comma() {
        let multiline =
            "{\n  \"jobs\": {\n    \"disabled\": true,\n    \"hook_timeout_s\": 4\n  }\n}\n";
        let after = edited(multiline, "jobs", false);
        assert_eq!(parse_text(&after), json!({"jobs": {"hook_timeout_s": 4}}));
        assert!(after.contains("hook_timeout_s"), "{after}");

        let last = "{\n  \"jobs\": {\n    \"hook_timeout_s\": 4,\n    \"disabled\": true\n  }\n}\n";
        let after = edited(last, "jobs", false);
        assert_eq!(parse_text(&after), json!({"jobs": {"hook_timeout_s": 4}}));

        let inline = "{\"jobs\":{\"disabled\": true, \"hook_timeout_s\": 4}}";
        let after = edited(inline, "jobs", false);
        assert_eq!(parse_text(&after), json!({"jobs": {"hook_timeout_s": 4}}));

        let commented = "{\n  \"jobs\": {\n    \"disabled\": true, // off for now\n    \"hook_timeout_s\": 4\n  }\n}\n";
        let after = edited(commented, "jobs", false);
        assert!(after.contains("// off for now"), "{after}");
        assert_eq!(parse_text(&after), json!({"jobs": {"hook_timeout_s": 4}}));
    }

    #[test]
    fn enabling_removes_a_disabled_key_whose_comma_is_on_a_later_line() {
        let later =
            "{\n  \"jobs\": {\n    \"disabled\": true\n    ,\n    \"hook_timeout_s\": 4\n  }\n}\n";
        let after = edited(later, "jobs", false);
        assert_eq!(parse_text(&after), json!({"jobs": {"hook_timeout_s": 4}}));

        // The comma leads the next property's own line, and CRLF ends each one.
        let leading = "{\r\n  \"jobs\": {\r\n    \"disabled\": true\r\n    , \"hook_timeout_s\": 4\r\n  }\r\n}\r\n";
        let after = edited(leading, "jobs", false);
        assert_eq!(parse_text(&after), json!({"jobs": {"hook_timeout_s": 4}}));

        // A trailing comma on a later line, with nothing after it.
        let trailing = "{\n  \"jobs\": {\n    \"disabled\": true\n\n    ,\n  }\n}\n";
        let after = edited(trailing, "jobs", false);
        assert_eq!(parse_text(&after), json!({"jobs": {}}));
    }

    #[test]
    fn editing_handles_a_closing_brace_with_a_trailing_comment() {
        let before = "{\n  \"a\": 1\n} // end\n";
        let after = edited(before, "jobs", true);
        assert!(after.ends_with("} // end\n"), "{after:?}");
        assert_eq!(
            parse_text(&after),
            json!({"a": 1, "jobs": {"disabled": true}})
        );
    }

    #[test]
    fn the_editor_refuses_broken_shapes_with_a_two_line_error() {
        let (problem, hint) = edit_plugin_disabled("{", "jobs", true).expect_err("bad jsonc");
        assert!(problem.contains("not valid JSONC"), "{problem}");
        assert!(!hint.is_empty());
        let (problem, hint) = edit_plugin_disabled("[]", "jobs", true).expect_err("not object");
        assert!(problem.contains("object at the top level"), "{problem}");
        assert!(hint.contains("{ }"), "{hint}");
        let (problem, hint) =
            edit_plugin_disabled("{\"jobs\": 3}", "jobs", true).expect_err("not object");
        assert!(problem.contains("`jobs`"), "{problem}");
        assert!(hint.contains("set `jobs` to an object"), "{hint}");
    }

    #[test]
    fn set_plugin_disabled_creates_private_files_and_preserves_existing_modes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("nested").join("config.json");
        let edit = super::set_plugin_disabled(&path, "jobs", true).expect("creates");
        assert!(edit.changed);
        let text = fs::read_to_string(&path).expect("written");
        assert_eq!(parse_text(&text), json!({"jobs": {"disabled": true}}));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(path.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
            fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        }
        let edit = super::set_plugin_disabled(&path, "jobs", true).expect("already disabled");
        assert!(!edit.changed);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o640
            );
        }
        let edit = super::set_plugin_disabled(&path, "jobs", false).expect("enables");
        assert!(edit.changed);
        assert_eq!(
            parse_text(&fs::read_to_string(&path).unwrap()),
            json!({"jobs": {}})
        );

        let absent = dir.path().join("missing").join("config.json");
        let edit = super::set_plugin_disabled(&absent, "jobs", false).expect("no-op");
        assert!(!edit.changed);
        assert!(
            !absent.exists(),
            "enabling an absent file must not create it"
        );
    }

    #[cfg(unix)]
    #[test]
    fn set_plugin_disabled_writes_through_a_symlinked_config() {
        use std::os::unix::fs::symlink;
        let dir = tree(&[("dotfiles/config.json", "{}")]);
        let target = dir.path().join("dotfiles/config.json");
        let path = dir.path().join("config.json");
        symlink(&target, &path).expect("link");

        super::set_plugin_disabled(&path, "jobs", true).expect("writes");

        assert_eq!(fs::read_link(&path).expect("still a link"), target);
        assert_eq!(
            parse_text(&fs::read_to_string(&target).unwrap()),
            json!({"jobs": {"disabled": true}})
        );
    }

    #[cfg(unix)]
    #[test]
    fn set_plugin_disabled_keeps_a_chain_of_relative_links_and_a_missing_target() {
        use std::os::unix::fs::symlink;
        let dir = tree(&[("home/.keep", "")]);
        let path = dir.path().join("home/config.json");
        symlink("second.json", &path).expect("link");
        symlink(
            "../dotfiles/config.json",
            dir.path().join("home/second.json"),
        )
        .expect("link");

        super::set_plugin_disabled(&path, "jobs", true).expect("writes");

        assert_eq!(fs::read_link(&path).unwrap(), Path::new("second.json"));
        assert_eq!(
            fs::read_link(dir.path().join("home/second.json")).unwrap(),
            Path::new("../dotfiles/config.json")
        );
        assert_eq!(
            parse_text(&fs::read_to_string(dir.path().join("dotfiles/config.json")).unwrap()),
            json!({"jobs": {"disabled": true}})
        );
    }

    #[cfg(unix)]
    #[test]
    fn set_plugin_disabled_leaves_a_link_alone_when_its_target_cannot_be_written() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let dir = tree(&[("locked/config.json", "{}")]);
        let locked = dir.path().join("locked");
        let path = dir.path().join("config.json");
        symlink("locked/config.json", &path).expect("link");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();

        let result = super::set_plugin_disabled(&path, "jobs", true);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();

        let error = result.expect_err("the target's directory is read-only");
        assert!(
            error.problem().contains("could not be written"),
            "{}",
            error.problem()
        );
        assert!(fs::read_link(&path).is_ok(), "the link survives");
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
    }

    #[cfg(unix)]
    #[test]
    fn set_plugin_disabled_waits_for_the_other_writer_and_keeps_its_edit() {
        use nix::fcntl::{Flock, FlockArg};
        let dir = tree(&[("config.json", "{}")]);
        let path = dir.path().join("config.json");
        let lock = fs::File::create(dir.path().join("config.json.lock")).expect("lock file");
        let lock = Flock::lock(lock, FlockArg::LockExclusive).expect("locked");

        let edited = path.clone();
        let edit = std::thread::spawn(move || super::set_plugin_disabled(&edited, "jobs", true));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!edit.is_finished(), "the edit did not wait for the lock");
        fs::write(&path, r#"{"tui": {"disabled": true}}"#).expect("the other writer");
        drop(lock);

        assert!(edit.join().expect("joins").expect("edits").changed);
        let written = parse_jsonc(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            written,
            Some(json!({"jobs": {"disabled": true}, "tui": {"disabled": true}}))
        );
    }

    #[cfg(unix)]
    #[test]
    fn set_plugin_disabled_refuses_to_write_when_it_cannot_lock() {
        let dir = tree(&[("config.json", "{}")]);
        let path = dir.path().join("config.json");
        fs::create_dir(dir.path().join("config.json.lock")).expect("a directory in the way");

        let error = super::set_plugin_disabled(&path, "jobs", true).expect_err("no lock");
        assert!(error.problem().contains("lock"), "{}", error.problem());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
    }

    #[test]
    fn set_plugin_disabled_leaves_no_lock_behind_when_nothing_changes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("home/config.json");
        let edit = super::set_plugin_disabled(&path, "jobs", false).expect("a no-op");
        assert!(!edit.changed);
        assert!(!dir.path().join("home").exists(), "nothing is created");
    }

    #[test]
    fn set_plugin_disabled_reports_a_file_write_failure() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.json");
        fs::create_dir(&path).expect("a directory takes the file's place");
        let error = super::set_plugin_disabled(&path, "jobs", true).expect_err("unreadable");
        assert!(
            error.problem().contains("could not be read"),
            "{}",
            error.problem()
        );
        assert_eq!(error.source(), Some(path.to_string_lossy().as_ref()));
    }
}
