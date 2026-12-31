use std::path::Path;

use serde_json::json;

use super::*;
use crate::config::{
    ConfigLayerState, LoadedConfig, Override, ResolvedSetting, check_user_settings, diagnose,
    load_tui_config,
};

struct Home(tempfile::TempDir);

impl Home {
    fn with(config: &Value) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join("config.json"), config.to_string()).expect("write");
        Self(dir)
    }

    fn sources(&self) -> Sources {
        Sources::new(self.0.path())
            .with_user_config(self.0.path().join("config.json"))
            .with_env("HOME", self.0.path().to_str().expect("utf8"))
    }

    /// The value in force at `key`, and what set it.
    fn in_force(&self, sources: &Sources, key: &str) -> Option<(Value, String)> {
        let settings = LoadedConfig::read(sources)
            .expect("it loads")
            .resolved_settings(&[]);
        let found = |setting: &ResolvedSetting| keys::display(&setting.key) == key;
        let setting = settings.into_iter().find(found)?;
        let source = setting
            .source
            .replace(self.0.path().to_str().expect("utf8"), "~");
        Some((setting.value, source))
    }

    fn ignored(&self, sources: &Sources) -> Vec<String> {
        let diagnosis = diagnose(&mut sources.clone());
        let layers = diagnosis.layers.iter();
        layers
            .flat_map(|layer| layer.ignored_keys.clone())
            .collect()
    }
}

fn from_block(value: Value) -> Option<(Value, String)> {
    Some((value, "~/config.json (experimental)".to_owned()))
}

/// A build whose `jobs` plugin takes one setting, and that has no other plugin.
fn only_jobs(setup: &PromptSetup, _: &Sources) -> bool {
    setup.plugins.iter().all(|(id, block)| {
        id == "jobs"
            && block
                .keys()
                .all(|key| key == "max_log_bytes" || key == crate::config::PLUGIN_LAYERS_KEY)
    })
}

#[test]
fn a_setting_under_experimental_applies_as_one_at_the_root_does() {
    let home = Home::with(&json!({
        "experimental": {
            "tui": { "bash_verbosity": "output" },
            "permissions": { "commands": { "rm": "deny" } },
        }
    }));
    let sources = home.sources();

    load_tui_config(&sources).expect("it loads");
    assert_eq!(
        home.in_force(&sources, "tui.bash_verbosity"),
        from_block(json!("output"))
    );
    assert_eq!(
        home.in_force(&sources, "permissions.commands.rm"),
        from_block(json!("deny"))
    );
    assert!(home.ignored(&sources).is_empty());
}

#[test]
fn the_root_wins_key_by_key() {
    let home = Home::with(&json!({
        "bash": { "default_timeout_s": 10 },
        "experimental": { "bash": { "default_timeout_s": 20, "max_timeout_s": 30 } }
    }));
    let sources = home.sources();

    assert_eq!(
        home.in_force(&sources, "bash.default_timeout_s"),
        Some((json!(10), "~/config.json".to_owned()))
    );
    assert_eq!(
        home.in_force(&sources, "bash.max_timeout_s"),
        from_block(json!(30))
    );
}

/// The reason for the block: a build that does not know a setting still starts.
#[test]
fn what_a_build_does_not_take_is_left_out_and_the_rest_applies() {
    let home = Home::with(&json!({
        "experimental": {
            "bash": { "default_timeout_s": 20, "new": 1 },
            "tui": { "bash_verbosity": "a_new_level", "start": 3 },
            "jobs": { "max_log_bytes": 5, "new": { "deep": [1] } },
            "new_plugin": { "a": 1, "b": 2 },
            "plugins": {},
            "experimental": { "bash": {} },
        }
    }));
    let sources = home.sources().with_plugins_check(only_jobs);

    assert_eq!(
        home.in_force(&sources, "bash.default_timeout_s"),
        from_block(json!(20))
    );
    assert_eq!(
        home.in_force(&sources, "jobs.max_log_bytes"),
        from_block(json!(5))
    );
    assert_eq!(home.in_force(&sources, "jobs.new.deep"), None);
    assert_eq!(
        home.ignored(&sources),
        [
            "experimental.bash.new",
            "experimental.jobs.new",
            "experimental.new_plugin",
            "experimental.plugins",
            "experimental.tui",
            "experimental.experimental",
        ]
    );
}

/// Without its API, the provider would be asked over the default one.
#[test]
fn a_provider_whose_preset_is_not_known_is_left_out_whole() {
    let home = Home::with(&json!({
        "experimental": { "providers": {
            "new": { "preset": "not_there_yet", "base_url": "https://new.example/v1" },
            "known": { "base_url": "https://known.example/v1", "new": true },
        } }
    }));
    let sources = home.sources();

    assert_eq!(home.in_force(&sources, "providers.new.base_url"), None);
    assert_eq!(
        home.in_force(&sources, "providers.known.base_url"),
        from_block(json!("https://known.example/v1"))
    );
    assert_eq!(
        home.ignored(&sources),
        [
            "experimental.providers.known.new",
            "experimental.providers.new"
        ]
    );
}

#[test]
fn the_block_can_complete_what_the_root_leaves_open() {
    let config = json!({
        "providers": { "p": { "base_url": "https://p.example/v1", "pricing": { "input_per_mtok": 1 } } },
        "experimental": { "providers": { "p": { "pricing": { "output_per_mtok": 2 } } } }
    });
    let home = Home::with(&config);

    LoadedConfig::read(&home.sources()).expect("it loads");
    check_user_settings(&home.sources(), Path::new("draft.json"), &config).expect("it is taken");
}

#[test]
fn a_wrong_setting_at_the_root_keeps_its_own_error() {
    let home = Home::with(&json!({
        "tui": { "bash_verbosity": "loud" },
        "experimental": { "bash": { "new": 1 } }
    }));

    let error = LoadedConfig::read(&home.sources()).expect_err("the root is wrong");
    assert!(error.problem().contains("tui.bash_verbosity"), "{error}");
    assert!(!error.to_string().contains("(experimental)"), "{error}");
}

#[test]
fn a_block_that_is_not_an_object_is_refused() {
    let home = Home::with(&json!({ "experimental": true }));
    let error = LoadedConfig::read(&home.sources()).expect_err("not an object");
    assert!(error.problem().contains("sets experimental to"), "{error}");
}

#[test]
fn a_project_may_not_set_the_block() {
    let home = Home::with(&json!({}));
    let project = home.0.path().join(".servo.json");
    std::fs::write(project, r#"{"experimental": {"bash": {}}}"#).expect("write");

    let error = LoadedConfig::read(&home.sources()).expect_err("user-only");
    assert!(
        error.problem().contains("only user config may set"),
        "{error}"
    );
}

#[test]
fn the_command_line_has_a_block_of_its_own_above_the_file() {
    let home = Home::with(&json!({ "bash": { "default_timeout_s": 10 } }));
    let set = |key: &str| Override::parse(key).expect("an override");
    let sources = home
        .sources()
        .with_override(set("experimental.bash.default_timeout_s=20"))
        .with_override(set("experimental.bash.new=1"));

    assert_eq!(
        home.in_force(&sources, "bash.default_timeout_s"),
        Some((json!(20), "-c (experimental)".to_owned()))
    );
    let diagnosis = diagnose(&mut sources.clone());
    let layer = diagnosis.layers.last().expect("the command line");
    assert_eq!(layer.state, ConfigLayerState::Loaded);
    assert_eq!(layer.ignored_keys, ["experimental.bash.new"]);
}

#[test]
fn an_unreleased_setting_is_refused_at_the_root_and_left_out_of_the_schema() {
    let unreleased: &[&[&str]] = &[&["jobs", "new"], &["providers", "*", "new"]];
    let refusal = |value: Value| refuse(&value, Path::new("config.json"), unreleased).err();

    assert_eq!(
        refusal(json!({ "experimental": { "jobs": { "new": 1 } } })),
        None
    );
    assert_eq!(
        refusal(json!({ "jobs": { "old": 1 }, "providers": 3 })),
        None
    );
    let error = refusal(json!({ "providers": { "a": {}, "b": { "new": 1 } } })).expect("refused");
    assert_eq!(
        error.problem(),
        "sets providers.b.new, which is experimental in this build"
    );
    assert!(error.hint().contains("experimental.providers.b.new"));

    let block = json!({ "properties": { "new": {}, "old": {} } });
    let mut schema = json!({ "properties": {
        "jobs": block, "providers": { "additionalProperties": block }
    } });
    leave_out(&mut schema, unreleased);
    let left = json!({ "properties": { "old": {} } });
    assert_eq!(
        schema,
        json!({ "properties": { "jobs": left, "providers": { "additionalProperties": left } } })
    );
}

#[test]
fn an_unreleased_setting_is_written_where_it_works() {
    let unreleased: &[&[&str]] = &[&["update", "new"]];
    assert_eq!(placed_key("update.auto", unreleased), "update.auto");
    let key = placed_key("update.new", unreleased);
    assert_eq!(key, "experimental.update.new");
}

#[test]
fn a_setting_below_an_unreleased_one_is_written_with_it() {
    let key = placed_path(&["app", "bash_verbosity", "new"]);
    assert_eq!(key, ["experimental", "app", "bash_verbosity", "new"]);
    let released = ["search", "searxng", "url"];
    assert_eq!(placed_path(&released), released);
    assert_eq!(placed_path(&["search", "disabled"]), ["search", "disabled"]);
    assert_eq!(placed_path(&["search"]), ["search"]);
}

#[test]
fn a_released_setting_works_at_the_root_and_under_the_block() {
    assert_eq!(written_key("update.auto"), "update.auto");
    let on = |config: Value| {
        let home = Home::with(&config);
        LoadedConfig::read(&home.sources()).map(|config| config.update().auto)
    };
    let placed = json!({ "experimental": { "update": { "auto": true } } });
    assert!(on(placed).expect("it loads"));
    assert!(!on(json!({ "update": { "check": true } })).expect("it loads"));
    assert!(on(json!({ "update": { "auto": true } })).expect("it loads"));
}

/// A build whose `jobs` takes `here` from a project alone.
fn here_is_of_a_project(setup: &PromptSetup, _: &Sources) -> bool {
    let layers = setup
        .plugins
        .values()
        .filter_map(|block| block.get(crate::config::PLUGIN_LAYERS_KEY));
    let mut layers = layers.filter_map(Value::as_array).flatten();
    layers.all(|layer| layer["settings"].get("here").is_none() || layer["scope"] == "project")
}

#[test]
fn the_block_is_tried_with_the_layers_of_the_read() {
    let home = Home::with(&json!({}));
    std::fs::write(
        home.0.path().join(".servo.json"),
        r#"{"jobs": {"here": 1}}"#,
    )
    .expect("write");
    let content = crate::ProjectContent::resolve(home.0.path()).expect("content");
    let sources = home.sources().with_plugins_check(here_is_of_a_project);
    let store = crate::TrustStore::for_env(&sources.env).expect("a store");
    store.grant(&content).expect("trusted");
    let set = Override::parse("experimental.bash.default_timeout_s=20").expect("an override");
    let sources = sources.with_override(set);

    assert_eq!(home.ignored(&sources), Vec::<String>::new());
    assert_eq!(
        home.in_force(&sources, "bash.default_timeout_s"),
        Some((json!(20), "-c (experimental)".to_owned()))
    );
}

#[test]
fn the_block_applies_where_something_else_is_wrong() {
    let home = Home::with(&json!({
        "theme": "mine",
        "experimental": { "bash": { "default_timeout_s": 20, "new": 1 } }
    }));
    // The variable is what makes this config one that loads.
    let sources = home.sources().with_env("SERVO_THEME", "auto");
    assert_eq!(
        home.in_force(&sources, "bash.default_timeout_s"),
        from_block(json!(20))
    );

    // Without it nothing loads, and what is said is about the theme.
    let sources = home.sources();
    assert_eq!(home.ignored(&sources), ["experimental.bash.new"]);
    let error = LoadedConfig::read(&sources).expect_err("no such theme");
    assert!(error.problem().contains("mine"), "{error}");
    let themes = home.0.path().join(".servo/themes");
    std::fs::create_dir_all(&themes).expect("a folder");
    std::fs::write(themes.join("mine.json"), r#"{"extends": "dark"}"#).expect("a theme");
    assert_eq!(
        home.in_force(&sources, "bash.default_timeout_s"),
        from_block(json!(20))
    );
}
