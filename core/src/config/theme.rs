//! The `theme` setting and the user theme files it can name.
//!
//! A theme is one of the built-ins, or a file in the user themes directory that
//! starts from a built-in and replaces some of its tones. A name that is not a
//! plain file stem never reaches the file system, so a path cannot get in, and a
//! built-in always wins over a file of the same name.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::palette::{
    Code, Ground, Rgb, Role, Theme, hex, is_theme_name, parse_hex,
};
use servo_agent_plugin_sdk::protocol::rpc::{ThemeColors, ThemeFiles};
use servo_agent_plugin_sdk::{ThemeEntry, ThemeList};

use super::Sources;
use super::error::ConfigError;
use super::files::{parse_file, user_themes_dir};

/// The keys a theme file takes.
const KEYS: [&str; 5] = ["extends", "page", "roles", "code", "app"];

/// The colors of `app`, which the terminal has no use for. `app/page/src/model/themes.ts` says
/// what each is.
const APP: [&str; 21] = [
    "window",
    "card",
    "raised",
    "menu",
    "selected",
    "border",
    "text",
    "quiet",
    "accent",
    "link",
    "message",
    "button",
    "button_text",
    "selection",
    "warn",
    "good",
    "bad",
    "added",
    "removed",
    // One color for these is their background.
    "sidebar",
    "panel",
];

const PART: [&str; 7] = [
    "background",
    "raised",
    "selected",
    "border",
    "text",
    "quiet",
    "accent",
];

/// The parts of `app` that are objects with colors of their own.
const APP_PARTS: [(&str, &[&str]); 5] = [
    ("sidebar", &PART),
    ("panel", &PART),
    (
        "field",
        &[
            "background",
            "raised",
            "selected",
            "border",
            "text",
            "quiet",
            "accent",
            "lights",
        ],
    ),
    ("code", &["background", "text", "numbers"]),
    (
        "terminal",
        &[
            "background",
            "text",
            "cursor",
            "selection",
            "black",
            "red",
            "green",
            "yellow",
            "blue",
            "magenta",
            "cyan",
            "white",
            "bright_black",
            "bright_red",
            "bright_green",
            "bright_yellow",
            "bright_blue",
            "bright_magenta",
            "bright_cyan",
            "bright_white",
        ],
    ),
];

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
/// The themes that change the colors of an app: the built-in ones with high contrast, and the
/// files. The app draws `dark` and `light` itself, so a file that extends one of them has only
/// what it says.
#[must_use]
pub fn theme_files(sources: &Sources) -> ThemeFiles {
    let strong = ["dark-high-contrast", "light-high-contrast"];
    let built_ins = strong.iter().filter_map(|name| Theme::builtin(name));
    let built_ins = built_ins.map(|theme| colors(&theme, &Map::new()));
    let files = user_files(&sources.env)
        .into_iter()
        .filter(|(name, _)| Theme::builtin(name).is_none())
        .map(|(name, path)| {
            let read = find(&sources.env, &name).and_then(|theme| Ok(theme.zip(read(&path)?)));
            let listed = match read {
                Ok(Some((theme, file))) => colors(&theme, &file),
                Ok(None) => ThemeColors::new(name),
                Err(error) => ThemeColors::new(name).with_error(Some(error.problem().to_owned())),
            };
            listed.with_path(Some(path))
        });
    ThemeFiles::new(
        user_themes_dir(&sources.env),
        built_ins.chain(files).collect(),
    )
}

fn read(path: &Path) -> Result<Option<Map<String, Value>>, ConfigError> {
    Ok(parse_file(path)?.and_then(|file| file.as_object().cloned()))
}

/// What `theme` has for an app, where `file` is what its file says, or nothing for a built-in.
fn colors(theme: &Theme, file: &Map<String, Value>) -> ThemeColors {
    let base = file.get("extends").and_then(Value::as_str);
    let is_whole = base.is_none_or(|base| base.ends_with("-high-contrast"));
    let says = |block: &str, key: &str| {
        let entry = file.get(block).and_then(|block| block.get(key));
        is_whole || entry.is_some()
    };
    let roles = Role::TONED
        .into_iter()
        .filter(|role| says("roles", role.name()))
        .filter_map(|role| Some((role.name().to_owned(), hex(theme.role(role)?))));
    let code = Code::ALL
        .into_iter()
        .filter(|group| says("code", group.name()))
        .map(|group| (group.name().to_owned(), hex(theme.code(group))));
    let page = theme
        .page()
        .filter(|_| is_whole || file.contains_key("page"));
    ThemeColors::new(theme.name())
        .with_light(theme.ground() == Ground::Paper)
        .with_page(page.map(hex))
        .with_roles(roles.collect())
        .with_code(code.collect())
        .with_app(app(Path::new(""), file).unwrap_or_default())
}

/// The colors of `app`, where one of a part is called such as `sidebar.text`.
fn app(path: &Path, file: &Map<String, Value>) -> Result<BTreeMap<String, String>, ConfigError> {
    let all: Vec<&str> = APP
        .into_iter()
        .chain(APP_PARTS.map(|(part, _)| part))
        .collect();
    let mut found = BTreeMap::new();
    for (key, value) in object(path, file, "app")? {
        let at = format!("app.{key}");
        let part = APP_PARTS.iter().find(|(part, _)| part == key);
        if let (Some((part, names)), Some(entries)) = (part, value.as_object()) {
            for (name, value) in entries {
                let at = format!("{at}.{name}");
                if !names.contains(&name.as_str()) {
                    return Err(unknown(path, &at, names));
                }
                found.insert(format!("{part}.{name}"), hex(tone(path, &at, value)?));
            }
        } else if APP.contains(&key.as_str()) {
            let name = match part {
                Some((part, _)) => format!("{part}.background"),
                None => key.clone(),
            };
            found.insert(name, hex(tone(path, &at, value)?));
        } else if part.is_some() {
            return Err(not_an_object(path, &at, value));
        } else {
            let mut names = all.clone();
            names.sort_unstable();
            names.dedup();
            return Err(unknown(path, &at, &names));
        }
    }
    Ok(found)
}

fn object<'a>(
    path: &Path,
    file: &'a Map<String, Value>,
    block: &str,
) -> Result<impl Iterator<Item = (&'a String, &'a Value)>, ConfigError> {
    let entries = match file.get(block) {
        None => None,
        Some(Value::Object(entries)) => Some(entries),
        Some(value) => return Err(not_an_object(path, block, value)),
    };
    Ok(entries.into_iter().flatten())
}

fn not_an_object(path: &Path, block: &str, value: &Value) -> ConfigError {
    ConfigError::file(
        path,
        format!("sets {block} to {value}, which is not an object"),
        format!("write {block} as an object of #rrggbb colours"),
    )
}

fn unknown(path: &Path, at: &str, names: &[&str]) -> ConfigError {
    ConfigError::file(
        path,
        format!("sets {at}, which this build does not read"),
        format!("use one of: {}", names.join(", ")),
    )
}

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
    let theme = super::env::Variable::Theme;
    theme.set(&sources.env).map(|_| theme.name().to_owned())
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
    // The terminal has no use for them, but a mistake in them should not wait for the app.
    app(path, file)?;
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
    object(path, file, block)?
        .map(|(key, value)| {
            let at = format!("{block}.{key}");
            let Some(&entry) = all.iter().find(|entry| name(**entry) == key) else {
                let hint = if block == "roles" && key == "page" {
                    "the page is the top-level page key, beside roles: write \
                     \"page\": \"#rrggbb\", or null for no page"
                        .to_owned()
                } else {
                    let names = all.iter().map(|entry| name(*entry)).collect::<Vec<_>>();
                    return Err(unknown(path, &at, &names));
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
