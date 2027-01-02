use super::super::{
    ConfigEdit, Override, Sources, check_user_settings, load, load_tui_config, set_user_key_if,
};
use super::*;
use serde_json::json;
use servo_agent_plugin_sdk::palette::{Code, Ground, Role};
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
        ("{}", "has no extends", "dark, light"),
        ("// nothing yet\n", "has no extends", "dark, light"),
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
            "top-level page key",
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
fn the_theme_follows_the_terminal_when_nothing_selects_one() {
    let (dir, _) = home(&[]);
    let auto = Theme::builtin("auto").unwrap();
    assert!(auto.follows_page());
    assert_eq!(selected(&sources(&dir, None)), auto);
    assert_eq!(selected(&sources(&dir, Some("{}"))), auto);
}

#[test]
fn an_object_names_a_theme_for_each_page() {
    let (dir, _) = home(&[("dusk.json", r#"{ "extends": "dark-high-contrast" }"#)]);
    let named = |theme: &str| sources(&dir, Some(&format!(r#"{{ "theme": {theme} }}"#)));
    let theme = selected(&named(r#"{ "dark": "dusk" }"#));
    let dusk = Theme::builtin("dark-high-contrast").unwrap().named("dusk");
    let light = Theme::builtin("light").unwrap();
    assert_eq!(theme, Theme::following(dusk.clone(), light.clone()));
    let role = Role::Prose;
    let (on_dark, on_light) = (theme.on(Some(Ground::Dark)), theme.on(Some(Ground::Paper)));
    assert_eq!(on_dark.role(role), dusk.role(role));
    assert_eq!(on_light.role(role), light.role(role));
    assert_eq!(on_light.ground(), Ground::Paper);

    // The variable goes before both.
    let ansi = named(r#"{ "dark": "dusk" }"#).with_env("SERVO_THEME", "ansi");
    assert_eq!(selected(&ansi).name(), "ansi");

    for (theme, problem) in [
        (
            r#"{ "dark": "auto" }"#,
            "sets theme.dark to auto, which is not a theme for one page",
        ),
        (
            r#"{ "light": "nope" }"#,
            "sets theme.light to nope, which is not a theme for one page",
        ),
        (
            r#"{ "dusk": "dark" }"#,
            "sets theme.dusk, which this build does not read",
        ),
        (
            r#"{ "dark": 5 }"#,
            "sets theme.dark to a value where a string is expected",
        ),
    ] {
        assert_eq!(rejected(&named(theme)).problem(), problem, "{theme}");
    }
}

#[test]
fn a_theme_file_cannot_extend_the_one_that_follows_the_terminal() {
    let (dir, _) = home(&[("mine.json", r#"{ "extends": "auto" }"#)]);
    let refused = rejected(&sources(&dir, Some(r#"{ "theme": "mine" }"#)));
    assert!(
        refused.problem().ends_with("which cannot be a base"),
        "{}",
        refused.problem()
    );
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
    assert_eq!(file.problem(), "sets theme to nope, which is not a theme");
    assert_eq!(
        file.hint(),
        "use one of: auto, dark, light, dark-high-contrast, light-high-contrast, ansi, mine"
    );

    let variable = rejected(&sources(&dir, None).with_env("SERVO_THEME", "nope"));
    assert_eq!(variable.source(), Some("$SERVO_THEME"));
    assert_eq!(variable.problem(), "is nope, which is not a theme");
    assert_eq!(variable.hint(), file.hint());

    let flag = rejected(&with_theme(sources(&dir, None), &["theme=nope"]));
    assert_eq!(flag.source(), Some("-c"));
    assert_eq!(flag.problem(), "sets theme to nope, which is not a theme");
}

#[test]
fn a_name_that_is_not_a_plain_stem_is_refused_as_not_a_theme() {
    let valid = r#"{ "extends": "dark" }"#;
    let (dir, _) = home(&[("Upper.json", valid)]);
    fs::write(dir.path().join("escape.json"), valid).unwrap();
    for name in ["Upper", "../escape", "themes/Upper"] {
        let error = rejected(&sources(&dir, None).with_env("SERVO_THEME", name));
        assert_eq!(error.problem(), format!("is {name}, which is not a theme"));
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
            "auto",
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
    for entry in &list.entries[..6] {
        assert_eq!(
            (&entry.path, &entry.error),
            (&None, &None),
            "{}",
            entry.name
        );
    }
    let alpha = &list.entries[6];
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

    assert_eq!(list.entries.len(), 7);
    let shadow = &list.entries[6];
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
    assert_eq!(unknown.problem(), "nope is not a theme");
    assert_eq!(
        unknown.hint(),
        "use one of: auto, dark, light, dark-high-contrast, light-high-contrast, ansi, bad, mine"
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
    assert_eq!(error.problem(), "sets theme to nope, which is not a theme");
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

#[test]
fn an_app_gets_what_each_file_says_and_all_of_a_theme_with_high_contrast() {
    let forest = r##"{
        "extends": "dark", "page": "#101A15", "roles": { "accent": "#8fc26a" }, "code": { "type": "#7cc9b0" },
        "app": {
            "button": "#3f6b2f", "panel": "#1b211c",
            "sidebar": { "background": "#1d3327", "text": "#dfe8df" }, "terminal": { "bright_red": "#ff0000" },
        },
    }"##;
    let strong = r##"{ "extends": "light-high-contrast", "roles": { "accent": "#123456" } }"##;
    let (dir, _) = home(&[
        ("forest.json", forest),
        ("strong.json", strong),
        (
            "broken.json",
            r#"{ "extends": "dark", "app": { "window": "cream" } }"#,
        ),
        ("light.json", "{}"),
    ]);
    let listed = theme_files(&sources(&dir, None));
    assert_eq!(listed.folder, Some(dir.path().join("themes")));
    let names: Vec<&str> = listed.themes.iter().map(|it| it.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "dark-high-contrast",
            "light-high-contrast",
            "broken",
            "forest",
            "strong"
        ]
    );
    let [dark, _, broken, forest, strong] = &listed.themes[..] else {
        panic!("{listed:?}");
    };
    assert_eq!((dark.page.as_deref(), dark.light), (Some("#000000"), false));
    assert_eq!((dark.roles.len(), dark.code.len()), (23, 14));
    assert_eq!(
        broken.error.as_deref(),
        Some("sets app.window to \"cream\", which is not a colour")
    );
    assert_eq!(forest.page.as_deref(), Some("#101a15"));
    assert_eq!((forest.roles.len(), forest.code.len()), (1, 1));
    let app: Vec<(&str, &str)> = forest
        .app
        .iter()
        .map(|(name, color)| (name.as_str(), color.as_str()))
        .collect();
    assert_eq!(
        app,
        [
            ("button", "#3f6b2f"),
            ("panel.background", "#1b211c"),
            ("sidebar.background", "#1d3327"),
            ("sidebar.text", "#dfe8df"),
            ("terminal.bright_red", "#ff0000"),
        ]
    );
    assert!(strong.light);
    assert_eq!(
        (strong.roles.len(), strong.roles["accent"].as_str()),
        (23, "#123456")
    );
}

#[test]
fn a_mistake_in_the_colors_of_the_app_names_its_place() {
    for (app, problem) in [
        (r#"[]"#, "sets app to [], which is not an object"),
        (
            r##"{ "side": "#000000" }"##,
            "sets app.side, which this build does not read",
        ),
        (
            r##"{ "sidebar": { "font": "#000000" } }"##,
            "sets app.sidebar.font, which this build does not read",
        ),
        (
            r##"{ "terminal": "#000000" }"##,
            "sets app.terminal to \"#000000\", which is not an object",
        ),
        (
            r#"{ "panel": 3 }"#,
            "sets app.panel to 3, which is not a colour",
        ),
    ] {
        let text = format!(r#"{{ "extends": "dark", "app": {app} }}"#);
        let (dir, _) = home(&[("mine.json", &text)]);
        let error = load_theme(&sources(&dir, None), "mine").expect_err("it is refused");
        assert_eq!(error.problem(), problem);
    }
}
