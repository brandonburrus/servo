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
    let built_ins = Theme::BUILTIN.iter().map(|name| ThemeEntry {
        name: (*name).to_owned(),
        path: None,
        error: None,
    });
    let files = user_files(&sources.env).into_iter().map(|(name, path)| {
        let error = if Theme::builtin(&name).is_some() {
            Some("shadowed by the built-in theme of the same name".to_owned())
        } else {
            find(&sources.env, &name)
                .err()
                .map(|error| error.problem().to_owned())
        };
        ThemeEntry {
            name,
            path: Some(path),
            error,
        }
    });
    ThemeList {
        entries: built_ins.chain(files).collect(),
        overridden_by: overridden_by(sources),
    }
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
    find(&sources.env, name)?.ok_or_else(|| {
        ConfigError::global(format!("`{name}` is not a theme"), choices(&sources.env))
    })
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
        .filter(|name| **name != "ansi")
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    let Some(extends) = extends else {
        return Err(ConfigError::file(
            path,
            "has no `extends`",
            format!(
                "name the built-in theme to start from, as in `{{ \"extends\": \"dark\" }}`; \
                 one of: {bases}"
            ),
        ));
    };
    let name = extends.as_str();
    if name == Some("ansi") {
        return Err(ConfigError::file(
            path,
            format!("sets extends to {extends}, which cannot be a base"),
            format!(
                "`ansi` follows the terminal's own colours, so it has no tone to replace; \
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
            format!("write {block} as an object of `#rrggbb` colours"),
        ));
    };
    entries
        .iter()
        .map(|(key, value)| {
            let at = format!("{block}.{key}");
            let Some(&entry) = all.iter().find(|entry| name(**entry) == key) else {
                let hint = if block == "roles" && key == "page" {
                    "the page is the top-level `page` key, beside `roles`: write \
                     `\"page\": \"#rrggbb\"`, or null for no page"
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
            "write it as `#rrggbb`, for example #49c0b6",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::super::{
        ConfigEdit, Override, Sources, check_user_settings, load, load_tui_config, set_user_key_if,
    };
    use super::*;
    use serde_json::json;
    use servo_agent_sdk::palette::{Code, Role};
    use std::fs;

    /// A servo home whose themes directory holds `files`, and the environment
    /// that points at it.
    fn home(files: &[(&str, &str)]) -> (tempfile::TempDir, BTreeMap<String, String>) {
        let dir = tempfile::tempdir().expect("temp dir");
        let themes = dir.path().join("themes");
        fs::create_dir_all(&themes).expect("mkdir");
        for (name, text) in files {
            fs::write(themes.join(name), text).expect("write");
        }
        let env = BTreeMap::from([("SERVO_HOME".to_owned(), dir.path().display().to_string())]);
        (dir, env)
    }

    #[test]
    fn a_built_in_name_is_that_theme() {
        let (_dir, env) = home(&[]);
        for name in Theme::BUILTIN {
            assert_eq!(find(&env, name).unwrap(), Theme::builtin(name), "{name}");
        }
    }

    #[test]
    fn a_user_theme_is_its_base_with_the_overrides_applied() {
        let (_dir, env) = home(&[(
            "mine.json",
            "\u{feff}// a team palette\n{\n  \"extends\": \"light\",\n  \"page\": \"#1b1b1f\",\n  \
             /* two roles */\n  \"roles\": { \"accent\": \"#49c0b6\", \"alert\": \"#ff0000\", },\n  \
             \"code\": { \"keyword\": \"#da0caa\", },\n}\n",
        )]);
        let expected = Theme::builtin("light")
            .unwrap()
            .with_role(Role::Page, (0x1b, 0x1b, 0x1f))
            .with_role(Role::Accent, (0x49, 0xc0, 0xb6))
            .with_role(Role::Alert, (0xff, 0x00, 0x00))
            .with_code(Code::Keyword, (0xda, 0x0c, 0xaa))
            .named("mine");
        assert_eq!(find(&env, "mine").unwrap(), Some(expected));
    }

    #[test]
    fn an_absent_page_keeps_the_base_page() {
        let (_dir, env) = home(&[("plain.json", r#"{ "extends": "light" }"#)]);
        let theme = find(&env, "plain").unwrap().expect("a theme");
        assert_eq!(theme.page(), Theme::builtin("light").unwrap().page());
        assert!(theme.page().is_some());
        assert_eq!(theme.name(), "plain");
    }

    #[test]
    fn a_null_page_paints_no_page() {
        let (_dir, env) = home(&[("bare.json", r#"{ "extends": "dark", "page": null }"#)]);
        let theme = find(&env, "bare").unwrap().expect("a theme");
        assert_eq!(theme.page(), None);
        assert_eq!(
            theme,
            Theme::dark().without_page().named("bare"),
            "nothing else changes"
        );
    }

    /// The error the file at `themes/<name>.json` gives when selected.
    fn refused(files: &[(&str, &str)], name: &str) -> ConfigError {
        let (dir, env) = home(files);
        let error = find(&env, name).expect_err("the file is refused");
        let file = dir.path().join("themes").join(format!("{name}.json"));
        assert_eq!(error.source(), Some(file.display().to_string().as_str()));
        error
    }

    #[test]
    fn a_theme_file_that_cannot_be_used_is_refused_naming_the_file_and_key() {
        for (text, problem, hint) in [
            ("{}", "has no `extends`", "dark, light"),
            ("// nothing yet\n", "has no `extends`", "dark, light"),
            (
                r#"{ "extends": "nope" }"#,
                r#"sets extends to "nope", which is not a built-in theme"#,
                "dark-high-contrast",
            ),
            (
                r#"{ "extends": 5 }"#,
                "sets extends to 5, which is not a built-in theme",
                "light-high-contrast",
            ),
            (
                r#"{ "extends": "ansi" }"#,
                r#"sets extends to "ansi", which cannot be a base"#,
                "follows the terminal",
            ),
            (
                r#"{ "extends": "base" }"#,
                r#"sets extends to "base", which is another theme file"#,
                "not another file",
            ),
            (
                r##"{ "extends": "dark", "accent": "#ffffff" }"##,
                "sets accent, which this build does not read",
                "extends, page, roles, code",
            ),
            (
                r#"{ "extends": "dark", "page": 5 }"#,
                "sets page to 5, which is not a colour",
                "#rrggbb",
            ),
            (
                r##"{ "extends": "dark", "roles": { "accent": "teal" } }"##,
                r#"sets roles.accent to "teal", which is not a colour"#,
                "#rrggbb",
            ),
            (
                r##"{ "extends": "dark", "roles": { "accent": "#fff" } }"##,
                r##"sets roles.accent to "#fff", which is not a colour"##,
                "#rrggbb",
            ),
            (
                r##"{ "extends": "dark", "roles": { "accent": "#aabbccdd" } }"##,
                r##"sets roles.accent to "#aabbccdd", which is not a colour"##,
                "#rrggbb",
            ),
            (
                r#"{ "extends": "dark", "roles": { "accent": 5 } }"#,
                "sets roles.accent to 5, which is not a colour",
                "#rrggbb",
            ),
            (
                r#"{ "extends": "dark", "code": { "keyword": "red" } }"#,
                r#"sets code.keyword to "red", which is not a colour"#,
                "#rrggbb",
            ),
            (
                r##"{ "extends": "dark", "roles": { "sparkle": "#000000" } }"##,
                "sets roles.sparkle, which this build does not read",
                "prose, dim, faint, accent",
            ),
            (
                r##"{ "extends": "dark", "code": { "sparkle": "#000000" } }"##,
                "sets code.sparkle, which this build does not read",
                "keyword, string, function",
            ),
            (
                r##"{ "extends": "dark", "code": { "page": "#000000" } }"##,
                "sets code.page, which this build does not read",
                "keyword, string, function",
            ),
            (
                r##"{ "extends": "dark", "roles": { "page": "#000000" } }"##,
                "sets roles.page, which this build does not read",
                "top-level `page` key",
            ),
            (
                r##"{ "extends": "dark", "roles": ["#000000"] }"##,
                r##"sets roles to ["#000000"], which is not an object"##,
                "object",
            ),
            (
                r##"{ "extends": "dark", "code": "#000000" }"##,
                r##"sets code to "#000000", which is not an object"##,
                "object",
            ),
            (
                r#"["dark"]"#,
                "must hold a JSON object at the top level",
                "wrap",
            ),
        ] {
            let error = refused(
                &[
                    ("base.json", r#"{ "extends": "dark" }"#),
                    ("bad.json", text),
                ],
                "bad",
            );
            assert_eq!(error.problem(), problem, "{text}");
            assert!(error.hint().contains(hint), "{text}: {}", error.hint());
        }
    }

    #[test]
    fn a_theme_file_with_a_syntax_error_names_the_line_and_column() {
        let error = refused(&[("bad.json", "{\n  \"extends\": ,\n}")], "bad");
        assert!(
            error.problem().starts_with("is not valid JSONC: "),
            "{}",
            error.problem()
        );
        assert!(error.problem().contains("line 2"), "{}", error.problem());
    }

    #[test]
    fn a_built_in_name_wins_over_a_file_of_the_same_name() {
        let (_dir, env) = home(&[("dark.json", "{ not even json")]);
        assert_eq!(find(&env, "dark").unwrap(), Some(Theme::dark()));
    }

    #[test]
    fn a_missing_file_or_themes_directory_is_no_such_theme() {
        let (_dir, env) = home(&[]);
        assert_eq!(find(&env, "nope").unwrap(), None);
        assert_eq!(find(&BTreeMap::new(), "nope").unwrap(), None);
    }

    #[test]
    fn a_name_that_is_not_a_plain_stem_never_reaches_the_file_system() {
        let valid = r#"{ "extends": "dark" }"#;
        let (dir, env) = home(&[("Upper.json", valid), ("with space.json", valid)]);
        fs::write(dir.path().join("escape.json"), valid).unwrap();
        let long = "a".repeat(65);
        for name in [
            "Upper",
            "with space",
            "../escape",
            "a/b",
            "/etc/passwd",
            ".hidden",
            "",
            long.as_str(),
        ] {
            assert_eq!(find(&env, name).unwrap(), None, "{name:?}");
        }
    }

    /// Sources for a home at `dir` whose user config holds `config`, and no
    /// repository around it.
    fn sources(dir: &tempfile::TempDir, config: Option<&str>) -> Sources {
        let path = dir.path().join("config.json");
        if let Some(config) = config {
            fs::write(&path, config).unwrap();
        }
        Sources::new(dir.path())
            .with_user_config(path)
            .with_env("SERVO_HOME", &dir.path().display().to_string())
    }

    fn with_theme(mut sources: Sources, items: &[&str]) -> Sources {
        for item in items {
            sources = sources.with_override(Override::parse(item).expect("a well-formed override"));
        }
        sources
    }

    fn selected(sources: &Sources) -> Theme {
        load_tui_config(sources).expect("the config loads").theme
    }

    fn rejected(sources: &Sources) -> ConfigError {
        load_tui_config(sources).expect_err("the theme is refused")
    }

    #[test]
    fn dark_is_the_theme_when_nothing_selects_one() {
        let (dir, _) = home(&[]);
        assert_eq!(selected(&sources(&dir, None)), Theme::dark());
        assert_eq!(selected(&sources(&dir, Some("{}"))), Theme::dark());
    }

    #[test]
    fn the_theme_key_selects_a_built_in_or_a_user_theme() {
        let (dir, _) = home(&[("mine.json", r#"{ "extends": "light", "page": null }"#)]);
        let built_in = sources(&dir, Some(r#"{ "theme": "light-high-contrast" }"#));
        assert_eq!(
            selected(&built_in),
            Theme::builtin("light-high-contrast").unwrap()
        );
        let user = sources(&dir, Some(r#"{ "theme": "mine" }"#));
        assert_eq!(
            selected(&user),
            Theme::builtin("light")
                .unwrap()
                .without_page()
                .named("mine")
        );
    }

    #[test]
    fn servo_theme_light_selects_the_light_theme() {
        let (dir, _) = home(&[]);
        let light = sources(&dir, None).with_env("SERVO_THEME", "light");
        assert_eq!(selected(&light), Theme::builtin("light").unwrap());
    }

    #[test]
    fn a_loaded_config_carries_the_theme_it_selects() {
        let (dir, _) = home(&[]);
        let config = json!({
            "model": { "default": "openai/gpt-5" },
            "providers": {
                "openai": { "base_url": "https://api.openai.com/v1", "api_key_env": "KEY" }
            },
            "theme": "light",
        });
        let sources = sources(&dir, Some(&config.to_string())).with_env("KEY", "k");

        assert_eq!(load(&sources, None).unwrap().tui.theme.name(), "light");
        let variable = sources.with_env("SERVO_THEME", "ansi");
        assert_eq!(load(&variable, None).unwrap().tui.theme.name(), "ansi");
    }

    #[test]
    fn the_variable_outranks_the_file_and_an_override_outranks_the_variable() {
        let (dir, _) = home(&[]);
        let file = sources(&dir, Some(r#"{ "theme": "light" }"#));
        assert_eq!(selected(&file).name(), "light");
        let variable = file.with_env("SERVO_THEME", "ansi");
        assert_eq!(selected(&variable).name(), "ansi");
        let flag = with_theme(variable, &["theme=dark-high-contrast"]);
        assert_eq!(selected(&flag).name(), "dark-high-contrast");
    }

    #[test]
    fn an_empty_variable_counts_as_unset() {
        let (dir, _) = home(&[]);
        let file = sources(&dir, Some(r#"{ "theme": "light" }"#)).with_env("SERVO_THEME", "");
        assert_eq!(selected(&file).name(), "light");
    }

    #[test]
    fn a_bad_variable_yields_to_an_override_that_names_a_theme() {
        let (dir, _) = home(&[]);
        let flag = with_theme(
            sources(&dir, None).with_env("SERVO_THEME", "nope"),
            &["theme=light"],
        );
        assert_eq!(selected(&flag).name(), "light");
    }

    #[test]
    fn an_unknown_theme_is_refused_naming_where_it_came_from_and_what_exists() {
        let (dir, _) = home(&[("mine.json", r#"{ "extends": "dark" }"#)]);
        let config = dir.path().join("config.json").display().to_string();

        let file = rejected(&sources(&dir, Some(r#"{ "theme": "nope" }"#)));
        assert_eq!(file.source(), Some(config.as_str()));
        assert_eq!(file.problem(), "sets theme to `nope`, which is not a theme");
        assert_eq!(
            file.hint(),
            "use one of: dark, light, dark-high-contrast, light-high-contrast, ansi, mine"
        );

        let variable = rejected(&sources(&dir, None).with_env("SERVO_THEME", "nope"));
        assert_eq!(variable.source(), Some("$SERVO_THEME"));
        assert_eq!(variable.problem(), "is `nope`, which is not a theme");
        assert_eq!(variable.hint(), file.hint());

        let flag = rejected(&with_theme(sources(&dir, None), &["theme=nope"]));
        assert_eq!(flag.source(), Some("-c"));
        assert_eq!(flag.problem(), "sets theme to `nope`, which is not a theme");
    }

    #[test]
    fn a_name_that_is_not_a_plain_stem_is_refused_as_not_a_theme() {
        let valid = r#"{ "extends": "dark" }"#;
        let (dir, _) = home(&[("Upper.json", valid)]);
        fs::write(dir.path().join("escape.json"), valid).unwrap();
        for name in ["Upper", "../escape", "themes/Upper"] {
            let error = rejected(&sources(&dir, None).with_env("SERVO_THEME", name));
            assert_eq!(
                error.problem(),
                format!("is `{name}`, which is not a theme")
            );
        }
    }

    #[test]
    fn a_selected_theme_file_that_cannot_be_used_names_the_theme_file() {
        let (dir, _) = home(&[("bad.json", r#"{ "extends": "ansi" }"#)]);
        let error = rejected(&sources(&dir, Some(r#"{ "theme": "bad" }"#)));
        let file = dir.path().join("themes/bad.json").display().to_string();
        assert_eq!(error.source(), Some(file.as_str()));
        assert!(
            error.problem().contains("cannot be a base"),
            "{}",
            error.problem()
        );
    }

    #[test]
    fn a_project_file_may_not_choose_the_theme() {
        let (dir, _) = home(&[]);
        fs::write(dir.path().join(".servo.json"), r#"{ "theme": "light" }"#).unwrap();
        let error = rejected(&sources(&dir, None));
        let project = dir.path().join(".servo.json").display().to_string();
        assert_eq!(error.source(), Some(project.as_str()));
        assert_eq!(
            error.problem(),
            "sets theme, which only user config may set"
        );
    }

    fn names(list: &ThemeList) -> Vec<&str> {
        list.entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect()
    }

    #[test]
    fn the_built_ins_are_listed_first_then_the_files_by_name() {
        let valid = r#"{ "extends": "dark" }"#;
        let (dir, _) = home(&[
            ("zed.json", valid),
            ("alpha.json", valid),
            ("mid_1.json", valid),
        ]);
        let list = list_themes(&sources(&dir, None));

        assert_eq!(
            names(&list),
            [
                "dark",
                "light",
                "dark-high-contrast",
                "light-high-contrast",
                "ansi",
                "alpha",
                "mid_1",
                "zed"
            ]
        );
        for entry in &list.entries[..5] {
            assert_eq!(
                (&entry.path, &entry.error),
                (&None, &None),
                "{}",
                entry.name
            );
        }
        let alpha = &list.entries[5];
        assert_eq!(alpha.path, Some(dir.path().join("themes/alpha.json")));
        assert_eq!(alpha.error, None);
        assert_eq!(list.overridden_by, None);
    }

    #[test]
    fn a_missing_themes_directory_lists_only_the_built_ins() {
        let dir = tempfile::tempdir().unwrap();
        let list = list_themes(&sources(&dir, None));
        assert_eq!(names(&list), Theme::BUILTIN);
        assert_eq!(
            names(&list_themes(&Sources::new(dir.path()))),
            Theme::BUILTIN
        );
    }

    #[test]
    fn a_file_named_like_a_built_in_is_listed_as_shadowed_and_never_read() {
        let (dir, _) = home(&[("dark.json", "{ not even json")]);
        let list = list_themes(&sources(&dir, None));

        assert_eq!(list.entries.len(), 6);
        let shadow = &list.entries[5];
        assert_eq!(shadow.name, "dark");
        assert_eq!(shadow.path, Some(dir.path().join("themes/dark.json")));
        assert_eq!(
            shadow.error.as_deref(),
            Some("shadowed by the built-in theme of the same name")
        );
        assert_eq!(list.entries[0].error, None, "the built-in itself is fine");
    }

    #[test]
    fn a_file_that_does_not_load_is_listed_with_the_reason() {
        let (dir, _) = home(&[
            ("bad.json", r#"{ "extends": "ansi" }"#),
            ("good.json", r#"{ "extends": "dark" }"#),
        ]);
        let list = list_themes(&sources(&dir, None));
        let bad = list
            .entries
            .iter()
            .find(|entry| entry.name == "bad")
            .unwrap();
        assert_eq!(
            bad.error.as_deref(),
            Some(r#"sets extends to "ansi", which cannot be a base"#)
        );
        let good = list
            .entries
            .iter()
            .find(|entry| entry.name == "good")
            .unwrap();
        assert_eq!(good.error, None);
    }

    #[test]
    fn what_could_never_be_selected_is_not_listed() {
        let valid = r#"{ "extends": "dark" }"#;
        let (dir, _) = home(&[
            ("Upper.json", valid),
            ("has space.json", valid),
            ("notes.txt", valid),
            ("theme.json.bak", valid),
        ]);
        fs::create_dir(dir.path().join("themes/folder.json")).unwrap();
        let list = list_themes(&sources(&dir, None));
        assert_eq!(names(&list), Theme::BUILTIN);
    }

    #[test]
    fn a_listing_says_what_decides_the_theme_above_the_file() {
        let (dir, _) = home(&[]);
        let plain = sources(&dir, Some(r#"{ "theme": "light" }"#));
        assert_eq!(list_themes(&plain).overridden_by, None);

        let empty = plain.clone().with_env("SERVO_THEME", "");
        assert_eq!(list_themes(&empty).overridden_by, None, "empty is unset");

        let variable = plain.with_env("SERVO_THEME", "ansi");
        assert_eq!(
            list_themes(&variable).overridden_by.as_deref(),
            Some("SERVO_THEME")
        );

        let flag = with_theme(variable, &["theme=dark", "theme=light"]);
        assert_eq!(
            list_themes(&flag).overridden_by.as_deref(),
            Some("-c theme=light"),
            "the last -c wins, and -c outranks the variable"
        );
    }

    #[test]
    fn a_theme_is_loaded_by_name_for_a_surface_that_lets_a_person_pick() {
        let (dir, _) = home(&[
            ("mine.json", r#"{ "extends": "light" }"#),
            ("bad.json", r#"{ "extends": "nope" }"#),
        ]);
        let sources = sources(&dir, None);
        assert_eq!(
            load_theme(&sources, "ansi").unwrap(),
            Theme::builtin("ansi").unwrap()
        );
        assert_eq!(
            load_theme(&sources, "mine").unwrap(),
            Theme::builtin("light").unwrap().named("mine")
        );

        let unknown = load_theme(&sources, "nope").unwrap_err();
        assert_eq!(unknown.source(), None);
        assert_eq!(unknown.problem(), "`nope` is not a theme");
        assert_eq!(
            unknown.hint(),
            "use one of: dark, light, dark-high-contrast, light-high-contrast, ansi, bad, mine"
        );
        let broken = load_theme(&sources, "bad").unwrap_err();
        let file = dir.path().join("themes/bad.json").display().to_string();
        assert_eq!(broken.source(), Some(file.as_str()));
    }

    /// `servo config set theme <name>` as the CLI runs it: the candidate file is
    /// checked on its own, and only a file that passes is written.
    fn set_theme(sources: &Sources, name: &str) -> Result<ConfigEdit, ConfigError> {
        let path = sources.user_config.clone().unwrap();
        set_user_key_if(sources, &["theme".to_owned()], &json!(name), |candidate| {
            check_user_settings(sources, &path, candidate).map(|_| ())
        })
    }

    #[test]
    fn setting_a_theme_that_does_not_exist_is_refused_and_leaves_the_file_alone() {
        let before = "{\n  // mine\n  \"tui\": { \"bash_verbosity\": \"output\", },\n}\n";
        let (dir, _) = home(&[]);
        let sources = sources(&dir, Some(before));

        let error = set_theme(&sources, "nope").expect_err("there is no such theme");

        let config = dir.path().join("config.json");
        assert_eq!(error.source(), Some(config.display().to_string().as_str()));
        assert_eq!(
            error.problem(),
            "sets theme to `nope`, which is not a theme"
        );
        assert_eq!(fs::read_to_string(config).unwrap(), before);
    }

    #[test]
    fn setting_a_theme_whose_file_cannot_be_used_is_refused_and_leaves_the_file_alone() {
        let (dir, _) = home(&[("bad.json", r#"{ "extends": "nope" }"#)]);
        let sources = sources(&dir, Some("{}"));

        let error = set_theme(&sources, "bad").expect_err("the theme file is broken");

        let file = dir.path().join("themes/bad.json").display().to_string();
        assert_eq!(error.source(), Some(file.as_str()));
        assert_eq!(
            fs::read_to_string(dir.path().join("config.json")).unwrap(),
            "{}"
        );
    }

    #[test]
    fn setting_a_built_in_or_a_user_theme_is_written() {
        let (dir, _) = home(&[("mine.json", r#"{ "extends": "light" }"#)]);
        let sources = sources(&dir, Some("{ // mine\n}\n"));

        assert!(set_theme(&sources, "light").unwrap().changed);
        assert!(set_theme(&sources, "mine").unwrap().changed);

        let text = fs::read_to_string(dir.path().join("config.json")).unwrap();
        assert!(text.contains("// mine"), "{text}");
        assert_eq!(selected(&sources).name(), "mine");
    }

    #[test]
    fn a_bad_variable_does_not_stop_the_file_from_being_written() {
        let (dir, _) = home(&[]);
        let sources = sources(&dir, Some("{}")).with_env("SERVO_THEME", "nope");

        assert!(set_theme(&sources, "light").unwrap().changed);

        assert_eq!(
            fs::read_to_string(dir.path().join("config.json")).unwrap(),
            "{\n  \"theme\": \"light\"\n}"
        );
    }
}
