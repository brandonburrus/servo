//! The `theme` setting and the user theme files it can name.
//!
//! A theme is one of the built-ins, or a file in the user themes directory that
//! starts from a built-in and replaces some of its tones. A name that is not a
//! plain file stem never reaches the file system, so a path cannot get in, and a
//! built-in always wins over a file of the same name.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use servo_agent_sdk::palette::{Code, Rgb, Role, Theme, is_theme_name, parse_hex};
use servo_agent_sdk::{ThemeEntry, ThemeList};

use super::Sources;
use super::error::ConfigError;
use super::files::{parse_file, user_themes_dir};

/// The keys a theme file takes.
const KEYS: [&str; 4] = ["extends", "page", "roles", "code"];

/// The theme called `name`: a built-in, else the file of that name in the user
/// themes directory. `Ok(None)` means there is no such theme.
pub(super) fn find(
    env: &BTreeMap<String, String>,
    name: &str,
) -> Result<Option<Theme>, ConfigError> {
    if let Some(theme) = Theme::builtin(name) {
        return Ok(Some(theme));
    }
    // Only a plain stem is ever joined onto the directory, so a path cannot get in.
    if !is_theme_name(name) {
        return Ok(None);
    }
    let Some(dir) = user_themes_dir(env) else {
        return Ok(None);
    };
    let path = dir.join(format!("{name}.json"));
    let Some(file) = parse_file(&path)? else {
        return Ok(None);
    };
    let file = file.as_object().expect("a parsed file is an object");
    build(&path, name, file).map(Some)
}

/// Every theme a person can select: the built-ins, then the files in the user
/// themes directory.
///
/// Each file is tried, so a listing can say which would fail when selected. One
/// named like a built-in is listed and never read, because the built-in wins.
#[must_use]
pub fn list_themes(sources: &Sources) -> ThemeList {
    let built_ins = Theme::BUILTIN
        .iter()
        .map(|name| ThemeEntry::new((*name).to_owned()));
    let files = user_files(&sources.env).into_iter().map(|(name, path)| {
        let error = if Theme::builtin(&name).is_some() {
            Some("shadowed by the built-in theme of the same name".to_owned())
        } else {
            find(&sources.env, &name)
                .err()
                .map(|error| error.problem().to_owned())
        };
        ThemeEntry::new(name)
            .with_path(Some(path))
            .with_error(error)
    });
    ThemeList::default()
        .with_entries(built_ins.chain(files).collect())
        .with_overridden_by(overridden_by(sources))
}

/// What decides the theme above the user config file: the last `-c theme`, else
/// a non-empty `SERVO_THEME`.
fn overridden_by(sources: &Sources) -> Option<String> {
    if let Some(item) = sources
        .overrides
        .iter()
        .rev()
        .find(|item| item.key == ["theme"])
    {
        let value = item
            .value
            .as_str()
            .map_or_else(|| item.value.to_string(), str::to_owned);
        return Some(format!("-c theme={value}"));
    }
    sources
        .env
        .get("SERVO_THEME")
        .filter(|value| !value.is_empty())
        .map(|_| "SERVO_THEME".to_owned())
}

/// The theme called `name`, for a surface that lets a person pick one.
pub fn load_theme(sources: &Sources, name: &str) -> Result<Theme, ConfigError> {
    find(&sources.env, name)?
        .ok_or_else(|| ConfigError::global(format!("{name} is not a theme"), choices(&sources.env)))
}

/// The theme files in the user themes directory by stem, in name order.
///
/// A stem that is not a plain theme name is left out, as is anything that is not a
/// file: neither could ever be selected. A directory that is missing or unreadable
/// holds no themes.
fn user_files(env: &BTreeMap<String, String>) -> BTreeMap<String, PathBuf> {
    let Some(entries) = user_themes_dir(env).and_then(|dir| std::fs::read_dir(dir).ok()) else {
        return BTreeMap::new();
    };
    entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "json") && path.is_file())
        .filter_map(|path| {
            let stem = path.file_stem()?.to_str()?.to_owned();
            is_theme_name(&stem).then_some((stem, path))
        })
        .collect()
}

/// What to say to a person who named a theme there is none of: the built-ins, then
/// the files found in the themes directory.
pub(super) fn choices(env: &BTreeMap<String, String>) -> String {
    let files = user_files(env);
    let files = files
        .keys()
        .map(String::as_str)
        .filter(|name| Theme::builtin(name).is_none());
    let names = Theme::BUILTIN.iter().copied().chain(files);
    format!("use one of: {}", names.collect::<Vec<_>>().join(", "))
}

/// A built-in with the file's tones laid over it, under the file's name.
///
/// There is no contrast check: a user theme is the person's own choice of tones.
fn build(path: &Path, name: &str, file: &Map<String, Value>) -> Result<Theme, ConfigError> {
    if let Some(key) = file.keys().find(|key| !KEYS.contains(&key.as_str())) {
        return Err(ConfigError::file(
            path,
            format!("sets {key}, which this build does not read"),
            format!("use one of: {}", KEYS.join(", ")),
        ));
    }
    let mut theme = base(path, file.get("extends"))?;
    match file.get("page") {
        None => {}
        Some(Value::Null) => theme = theme.without_page(),
        Some(page) => theme = theme.with_role(Role::Page, tone(path, "page", page)?),
    }
    for (role, tone) in tones(path, file, "roles", &Role::TONED, Role::name)? {
        theme = theme.with_role(role, tone);
    }
    for (group, tone) in tones(path, file, "code", &Code::ALL, Code::name)? {
        theme = theme.with_code(group, tone);
    }
    Ok(theme.named(name))
}

/// The built-in a file starts from. `ansi` is not one: it asks the terminal for
/// its own colours, so it has no tone of its own to replace.
fn base(path: &Path, extends: Option<&Value>) -> Result<Theme, ConfigError> {
    let bases = Theme::BUILTIN
        .iter()
        .filter(|name| !matches!(**name, "ansi" | "auto"))
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    let Some(extends) = extends else {
        return Err(ConfigError::file(
            path,
            "has no extends",
            format!(
                "name the built-in theme to start from, as in {{ \"extends\": \"dark\" }}; \
                 one of: {bases}"
            ),
        ));
    };
    let name = extends.as_str();
    if name == Some("auto") {
        return Err(ConfigError::file(
            path,
            format!("sets extends to {extends}, which cannot be a base"),
            format!("auto is one of two themes at a time; extend one of: {bases}"),
        ));
    }
    if name == Some("ansi") {
        return Err(ConfigError::file(
            path,
            format!("sets extends to {extends}, which cannot be a base"),
            format!(
                "ansi follows the terminal's own colours, so it has no tone to replace; \
                 extend one of: {bases}"
            ),
        ));
    }
    if let Some(theme) = name.and_then(Theme::builtin) {
        return Ok(theme);
    }
    let another_file = name.is_some_and(|name| {
        is_theme_name(name) && path.with_file_name(format!("{name}.json")).is_file()
    });
    Err(if another_file {
        ConfigError::file(
            path,
            format!("sets extends to {extends}, which is another theme file"),
            format!(
                "a theme extends a built-in, not another file; copy the tones you want into \
                 this one, and extend one of: {bases}"
            ),
        )
    } else {
        ConfigError::file(
            path,
            format!("sets extends to {extends}, which is not a built-in theme"),
            format!("extend one of: {bases}"),
        )
    })
}

/// The `block` object of a theme file as tones for the entries of `all` it names.
fn tones<T: Copy>(
    path: &Path,
    file: &Map<String, Value>,
    block: &str,
    all: &[T],
    name: fn(T) -> &'static str,
) -> Result<Vec<(T, Rgb)>, ConfigError> {
    let Some(value) = file.get(block) else {
        return Ok(Vec::new());
    };
    let Some(entries) = value.as_object() else {
        return Err(ConfigError::file(
            path,
            format!("sets {block} to {value}, which is not an object"),
            format!("write {block} as an object of #rrggbb colours"),
        ));
    };
    entries
        .iter()
        .map(|(key, value)| {
            let at = format!("{block}.{key}");
            let Some(&entry) = all.iter().find(|entry| name(**entry) == key) else {
                let hint = if block == "roles" && key == "page" {
                    "the page is the top-level page key, beside roles: write \
                     \"page\": \"#rrggbb\", or null for no page"
                        .to_owned()
                } else {
                    let names = all.iter().map(|entry| name(*entry)).collect::<Vec<_>>();
                    format!("use one of: {}", names.join(", "))
                };
                return Err(ConfigError::file(
                    path,
                    format!("sets {at}, which this build does not read"),
                    hint,
                ));
            };
            Ok((entry, tone(path, &at, value)?))
        })
        .collect()
}

/// One `#rrggbb` colour, which is the one spelling a theme file takes.
fn tone(path: &Path, key: &str, value: &Value) -> Result<Rgb, ConfigError> {
    value.as_str().and_then(parse_hex).ok_or_else(|| {
        ConfigError::file(
            path,
            format!("sets {key} to {value}, which is not a colour"),
            "write it as #rrggbb, for example #49c0b6",
        )
    })
}

#[cfg(test)]
mod tests;
