use serde_json::json;

use super::*;

fn sources(dir: &tempfile::TempDir, text: &str) -> Sources {
    let path = dir.path().join("config.json");
    std::fs::write(&path, text).expect("writes");
    Sources::new(dir.path()).with_user_config(path)
}

fn text(sources: &Sources) -> String {
    std::fs::read_to_string(sources.user_config.as_ref().expect("a path")).expect("reads")
}

fn accept(_: &Value) -> Result<(), ConfigError> {
    Ok(())
}

fn anthropic() -> NewProvider {
    NewProvider {
        api_key_env: Some("K".to_owned()),
        ..NewProvider::of(Preset::named("anthropic").expect("a preset"))
    }
}

#[test]
fn a_provider_and_the_default_model_are_written_together_and_comments_stay() {
    let dir = tempfile::tempdir().expect("temp dir");
    let sources = sources(&dir, "{\n  // mine\n  \"tui\": {},\n}\n");
    let provider = NewProvider {
        model: Some("claude-opus-5-6".to_owned()),
        default: true,
        ..anthropic()
    };
    let edit = add_provider(&sources, &provider, accept).expect("adds");
    assert!(edit.changed);
    assert!(text(&sources).contains("// mine"), "{}", text(&sources));
    let settings = read_user_config(&sources).expect("reads").settings;
    assert_eq!(
        settings,
        json!({
            "tui": {},
            "providers": {"anthropic": {"preset": "anthropic", "api_key_env": "K"}},
            "model": {"default": "anthropic/claude-opus-5-6"},
        })
    );
}

#[test]
fn a_model_that_is_not_the_default_is_named_in_the_entry() {
    let dir = tempfile::tempdir().expect("temp dir");
    let sources = sources(&dir, "{}");
    let provider = NewProvider {
        model: Some("m".to_owned()),
        ..anthropic()
    };
    add_provider(&sources, &provider, accept).expect("adds");
    let user = read_user_config(&sources).expect("reads");
    let key = ["providers", "anthropic", "models"].map(str::to_owned);
    assert_eq!(user.get(&key), Some(&json!({"m": {}})));
    assert!(user.get(&["model".to_owned()]).is_none());
}

#[test]
fn a_reviewer_is_written_in_place_of_the_one_before() {
    let dir = tempfile::tempdir().expect("temp dir");
    let sources = sources(
        &dir,
        r#"{"model": {"default": "a/m", "permissions": "a/n"}}"#,
    );
    let provider = NewProvider {
        model: Some("jev-1.16.0".to_owned()),
        reviewer: Some("jev-1.16.0".to_owned()),
        api_key_env: Some("K".to_owned()),
        ..NewProvider::of(Preset::named("typesafe").expect("a preset"))
    };
    add_provider(&sources, &provider, accept).expect("adds");
    let user = read_user_config(&sources).expect("reads");
    assert_eq!(
        user.settings,
        json!({
            "model": {"default": "a/m", "permissions": "typesafe/jev-1.16.0"},
            "providers": {"typesafe": {"preset": "typesafe", "api_key_env": "K"}},
        })
    );
}

#[test]
fn a_taken_name_a_bad_name_and_a_refused_file_write_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let before = r#"{"providers": {"anthropic": {}}}"#;
    let sources = sources(&dir, before);
    let taken = add_provider(&sources, &anthropic(), accept).expect_err("taken");
    assert!(
        taken.to_string().contains("already has a provider"),
        "{taken}"
    );
    for name in ["", "a/b", "a b", &"x".repeat(65)] {
        let provider = NewProvider {
            name: name.to_owned(),
            ..anthropic()
        };
        assert!(add_provider(&sources, &provider, accept).is_err(), "{name}");
    }
    let other = NewProvider {
        name: "work".to_owned(),
        ..anthropic()
    };
    let refused = add_provider(&sources, &other, |_| {
        Err(ConfigError::global("no", "because"))
    });
    assert!(refused.is_err());
    assert_eq!(text(&sources), before);
}

#[test]
fn a_new_provider_is_asked_where_its_preset_or_its_url_says() {
    let endpoint = anthropic().endpoint().expect("whole");
    assert_eq!(endpoint.api, "messages");
    assert_eq!(endpoint.key, KeySource::Env("K".to_owned()));

    let own = NewProvider {
        name: "work".to_owned(),
        preset: None,
        api: Some("responses".to_owned()),
        base_url: Some("https://llm.test/v1".to_owned()),
        api_key_env: None,
        model: None,
        default: false,
        effort: None,
        reviewer: None,
        permissions: None,
    };
    let endpoint = own.endpoint().expect("whole");
    assert_eq!(endpoint.base_url, "https://llm.test/v1");
    assert_eq!(endpoint.key, KeySource::Secret("provider/work".to_owned()));

    let local = NewProvider::of(Preset::named("ollama").expect("a preset"));
    assert_eq!(local.endpoint().expect("whole").key, KeySource::Unneeded);
}

#[test]
fn a_provider_goes_with_everything_under_it_unless_a_role_uses_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let before = r#"{"model": {"default": "a/m", "summarizer": "a/n"},
        "providers": {"a": {}, "b": {"models": {"x": {}}}}}"#;
    let sources = sources(&dir, before);
    let used = remove_provider(&sources, "a", accept).expect_err("in use");
    let said = used.to_string();
    assert!(
        said.contains("model.default and model.summarizer"),
        "{said}"
    );
    let missing = remove_provider(&sources, "c", accept).expect_err("not there");
    assert!(missing.to_string().contains("no provider called c"));
    assert_eq!(text(&sources), before);

    remove_provider(&sources, "b", accept).expect("removes");
    let user = read_user_config(&sources).expect("reads");
    assert_eq!(user.settings["providers"], json!({"a": {}}));
}

#[test]
fn a_model_with_no_provider_named_counts_for_its_family() {
    let settings = json!({"model": {"default": "claude-opus-5-6"}});
    assert_eq!(roles_on(&settings, "anthropic"), ["model.default"]);
    assert!(roles_on(&settings, "openai").is_empty());
}

/// A provider that a backup is on is in use, wherever the list is, unless it is its own.
#[test]
fn a_provider_that_serves_a_backup_counts_as_used() {
    let settings = json!({
        "model": {"backup": ["claude-opus-5-6", "spare/a"], "backup_switch": "ask"},
        "providers": {
            "main": {"models": {"big": {"backup": ["spare/a"]}}},
            "spare": {"models": {"a": {"backup": ["spare/b"]}}},
        },
    });
    assert_eq!(roles_on(&settings, "anthropic"), ["model.backup"]);
    assert_eq!(
        roles_on(&settings, "spare"),
        ["model.backup", "providers.main.models.big.backup"]
    );
    assert!(roles_on(&settings, "main").is_empty());
}

#[test]
fn an_effort_that_was_chosen_is_written_with_the_default_model() {
    let dir = tempfile::tempdir().expect("temp dir");
    let sources = sources(&dir, "{}");
    let provider = NewProvider {
        model: Some("m".to_owned()),
        default: true,
        effort: Some("high".to_owned()),
        ..anthropic()
    };
    add_provider(&sources, &provider, accept).expect("adds");
    let user = read_user_config(&sources).expect("reads");
    let models = ["providers", "anthropic", "models"].map(str::to_owned);
    assert_eq!(
        user.get(&models),
        Some(&json!({"m": {"default_reasoning_effort": "high"}}))
    );
    let default = ["model", "default"].map(str::to_owned);
    assert_eq!(user.get(&default), Some(&json!("anthropic/m")));
}

/// A provider that is only being looked at is read as it would be once it is added.
#[test]
fn a_new_provider_can_be_read_before_it_is_written() {
    let dir = tempfile::tempdir().expect("temp dir");
    let sources = sources(&dir, "{}").with_overrides(&[anthropic().as_override()]);
    let config = crate::config::load(&sources, Some("anthropic/any")).expect("loads");
    assert!(config.providers.contains_key("anthropic"));
    assert_eq!(text(&sources), "{}");
}

fn setting(path: &[&str], value: Value) -> (Vec<String>, Value) {
    (path.iter().map(|&name| name.to_owned()).collect(), value)
}

#[test]
fn the_settings_of_a_plugin_are_written_together_where_they_work() {
    let dir = tempfile::tempdir().expect("temp dir");
    let sources = sources(&dir, "{\n  // mine\n  \"tui\": {},\n}\n");
    let settings = [
        setting(&["strategy"], json!("searxng")),
        setting(&["searxng", "url"], json!("https://a.com")),
    ];
    let edit = save_plugin_settings(&sources, "search", &settings).expect("writes");
    assert!(edit.changed);
    assert!(text(&sources).contains("// mine"), "{}", text(&sources));
    let written = json!({"strategy": "searxng", "searxng": {"url": "https://a.com"}});
    let settings = read_user_config(&sources).expect("reads").settings;
    assert_eq!(settings["experimental"]["search"], written);
}

#[test]
fn a_plugin_writes_only_its_own_settings() {
    let dir = tempfile::tempdir().expect("temp dir");
    let sources = sources(&dir, "{}");
    let refused = [
        ("model", setting(&["default"], json!("a/b"))),
        ("Not an id", setting(&["a"], json!(1))),
        ("search", setting(&["disabled"], json!(true))),
        ("search", setting(&[], json!({}))),
    ];
    for (plugin, setting) in refused {
        let written = save_plugin_settings(&sources, plugin, &[setting]);
        assert!(written.is_err(), "{plugin}");
    }
    assert_eq!(text(&sources), "{}");
}
