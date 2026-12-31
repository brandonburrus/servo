use std::fs;

use serde_json::json;

use std::path::Path;

use super::super::ProjectConfigPolicy;
use super::*;
use crate::trust::{ProjectTrust, TrustStore};

/// The diagnosis alone. What it leaves in the sources is `review_tests`' to check.
fn diagnose(sources: &Sources) -> ConfigDiagnosis {
    super::diagnose(&mut sources.clone())
}

fn sources(dir: &Path) -> Sources {
    Sources::new(dir)
        .with_env("HOME", dir.to_str().expect("utf8"))
        .with_env("SERVO_API_KEY_ENV", "TEST_KEY")
        .with_env("TEST_KEY", "super-secret-value")
        .with_override(super::super::Override {
            key: vec!["model".to_owned(), "default".to_owned()],
            value: json!("openai/gpt"),
        })
        .with_override(super::super::Override {
            key: vec![
                "providers".to_owned(),
                "openai".to_owned(),
                "base_url".to_owned(),
            ],
            value: json!("https://example.test"),
        })
}

#[test]
fn collects_multiple_source_errors_and_keeps_valid_sources() {
    let dir = tempfile::tempdir().expect("temp");
    fs::create_dir(dir.path().join(".git")).expect("git");
    let user = dir.path().join("user.json");
    fs::write(&user, "{ not json").expect("write");
    fs::write(dir.path().join(".servo.json"), "{ \"sandbox\": 1 }").expect("write");
    let mut sources = sources(dir.path());
    sources.user_config = Some(user);
    let diagnosis = diagnose(&sources);
    assert!(
        diagnosis.errors.len() >= 2,
        "errors: {:?}",
        diagnosis.errors
    );
    assert!(diagnosis.settings.is_some());
    assert!(
        diagnosis
            .errors
            .iter()
            .all(|error| !error.problem().contains("super-secret-value"))
    );
}

/// A config that extracts cleanly but would be refused at load, because the
/// cached catalog says the model cannot take a knob, is an error to doctor too.
#[test]
fn a_request_knob_the_cached_catalog_refuses_is_reported_as_a_load_would() {
    let dir = tempfile::tempdir().expect("temp");
    let user = dir.path().join("user.json");
    fs::write(
        &user,
        r#"{"providers": {"openai": {"models": {"gpt": {"request": {"tool_choice": "auto"}}}}}}"#,
    )
    .expect("write");
    let home = dir.path().join(".servo");
    let mut sources = sources(dir.path());
    sources.user_config = Some(user);

    for (tool_call, refused) in [(false, true), (true, false)] {
        let catalog = json!({"openai": {"models": {"gpt": {"tool_call": tool_call}}}}).to_string();
        super::super::ModelCatalog::from_catalog(&catalog, 1)
            .expect("a catalog")
            .save(&super::super::ModelCatalog::cache_path(&home))
            .expect("cache");

        let diagnosis = diagnose(&sources);

        assert_eq!(
            diagnosis
                .errors
                .iter()
                .any(|error| error.problem().contains("without tool calling")),
            refused,
            "{:?}",
            diagnosis.errors
        );
        assert_eq!(
            diagnosis.errors.iter().any(|error| error.hint().contains(
                &super::super::ModelCatalog::cache_path(&home)
                    .display()
                    .to_string()
            )),
            refused,
            "{:?}",
            diagnosis.errors
        );
        assert!(diagnosis.settings.is_some(), "the rest is still diagnosed");
    }
}

#[test]
fn reports_untrusted_gated_keys_without_failing_trust() {
    let dir = tempfile::tempdir().expect("temp");
    fs::create_dir(dir.path().join(".git")).expect("git");
    fs::write(
        dir.path().join(".servo.json"),
        r#"{ "hello": { "mine": 1 } }"#,
    )
    .expect("write");
    let sources = sources(dir.path());
    let diagnosis = diagnose(&sources);
    assert_eq!(diagnosis.skipped.len(), 1);
    assert!(
        diagnosis
            .layers
            .iter()
            .any(|layer| !layer.skipped_keys.is_empty())
    );
    assert!(
        diagnosis
            .errors
            .iter()
            .all(|error| error.trust_gate().is_none())
    );
}

#[test]
fn descriptors_never_contain_secret_values() {
    let dir = tempfile::tempdir().expect("temp");
    let sources = sources(dir.path());
    let diagnosis = diagnose(&sources);
    let roles = &diagnosis.roles;
    assert!(roles.iter().all(|role| match &role.key {
        Some(KeySource::Env(name)) => name == "TEST_KEY",
        _ => false,
    }));
    let text = format!("{:?}", diagnosis.settings);
    assert!(!text.contains("super-secret-value"));
}

/// A git checkout with a `.servo.json`, a user config, and an isolated home.
fn checkout(user: &str, project: Option<&str>) -> (tempfile::TempDir, Sources) {
    let dir = tempfile::tempdir().expect("temp");
    fs::create_dir(dir.path().join(".git")).expect("git");
    let user_path = dir.path().join("user.json");
    fs::write(&user_path, user).expect("write");
    if let Some(project) = project {
        fs::write(dir.path().join(".servo.json"), project).expect("write");
    }
    let mut sources = Sources::new(dir.path())
        .with_env("HOME", dir.path().to_str().expect("utf8"))
        .with_env("K", "sk-test");
    sources.user_config = Some(user_path);
    (dir, sources)
}

const TWO_PROVIDERS: &str = r#"{
    "providers": {
        "main": {"base_url": "https://main.test", "api_key_env": "K"},
        "other": {"base_url": "https://other.test", "api_key_secret": "provider/other"}
    },
    "model": {"default": "main/big", "summarizer": "other/small", "decision": "main/big"}
}"#;

fn role_keys(diagnosis: &ConfigDiagnosis) -> Vec<(String, String, Option<KeySource>)> {
    diagnosis
        .roles
        .iter()
        .map(|role| (role.role.clone(), role.provider.clone(), role.key.clone()))
        .collect()
}

#[test]
fn each_role_reports_the_key_of_the_provider_it_resolves_to() {
    let (_dir, sources) = checkout(TWO_PROVIDERS, None);

    let diagnosis = diagnose(&sources);

    assert!(diagnosis.errors.is_empty(), "{:?}", diagnosis.errors);
    let main = Some(KeySource::Env("K".to_owned()));
    assert_eq!(
        role_keys(&diagnosis),
        [
            ("default".to_owned(), "main".to_owned(), main.clone()),
            (
                "summarizer".to_owned(),
                "other".to_owned(),
                Some(KeySource::Secret("provider/other".to_owned()))
            ),
            ("decision".to_owned(), "main".to_owned(), main.clone()),
            ("permissions".to_owned(), "main".to_owned(), main),
        ]
    );
    let settings = diagnosis.settings.expect("settings");
    assert_eq!(
        settings
            .providers
            .iter()
            .map(|provider| provider.name.as_str())
            .collect::<Vec<_>>(),
        ["main", "other"]
    );
}

#[test]
fn a_role_that_names_no_usable_provider_is_reported_and_left_out() {
    let (_dir, sources) = checkout(
        r#"{"providers": {"main": {"base_url": "https://main.test"}},
            "model": {"default": "main/big", "summarizer": "ghost/small"}}"#,
        None,
    );

    let diagnosis = diagnose(&sources);

    let problems: Vec<&str> = diagnosis.errors.iter().map(ConfigError::problem).collect();
    assert!(
        problems.iter().any(|problem| problem.contains("ghost")),
        "{problems:?}"
    );
    assert_eq!(
        diagnosis
            .roles
            .iter()
            .map(|role| role.role.as_str())
            .collect::<Vec<_>>(),
        ["default", "decision", "permissions"]
    );
}

#[test]
fn an_unusable_endpoint_for_the_default_model_is_reported_with_no_key() {
    for (provider, wanted) in [
        (
            r#"{"base_url": "https://m.test", "api_key_env": "K", "api_key_secret": "s"}"#,
            "ambiguous",
        ),
        (r#"{"api_key_env": "K"}"#, "has no base_url"),
    ] {
        let (_dir, sources) = checkout(
            &format!(
                r#"{{"providers": {{"main": {provider}}}, "model": {{"default": "main/big"}}}}"#
            ),
            None,
        );

        let diagnosis = diagnose(&sources);

        assert!(
            diagnosis
                .errors
                .iter()
                .any(|error| error.problem().contains(wanted)),
            "{provider}: {:?}",
            diagnosis.errors
        );
        assert_eq!(diagnosis.roles[0].key, None, "{provider}");
    }
}

/// Doctor finds usable what a session starts on, and unusable what it does not.
#[test]
fn the_environment_defines_a_provider_for_doctor_as_for_a_session() {
    let (_dir, sources) = checkout(r#"{"model": {"default": "env/big"}}"#, None);
    let address = sources
        .clone()
        .with_env("SERVO_BASE_URL", "https://env.test");
    let secret = KeySource::Secret("provider/env".to_owned());
    let cases = [
        (address.clone(), Some(secret)),
        (
            address.with_env("SERVO_API_KEY_ENV", "K"),
            Some(KeySource::Env("K".to_owned())),
        ),
        (sources.with_env("SERVO_API_KEY_ENV", "K"), None),
    ];
    for (sources, key) in cases {
        let diagnosis = diagnose(&sources);
        let loaded = super::super::load(&sources, None);
        assert_eq!(diagnosis.roles[0].key, key);
        assert_eq!(
            loaded
                .as_ref()
                .ok()
                .map(|config| config.endpoint.key.clone()),
            key
        );
        assert_eq!(diagnosis.errors.first(), loaded.as_ref().err());
    }
}

#[test]
fn doctor_and_a_session_find_the_same_wrong() {
    let by_api = r#"{"model": {"default": "p/m"}, "providers": {"p":
        {"api": "messages", "base_url_by_api": {"messages": "https://p.test"}, "api_key_env": "K"}}}"#;
    let decision = r#"{"model": {"default": "p/m", "summarizer": "p/s"}, "providers": {"p": {
        "base_url": "https://p.test", "api_key_env": "K",
        "models": {"s": {"backup": ["p/judge"]}}, "api_by_model": {"judge": "systemone"}}}}"#;
    let unset = r#"{"permissions": {"mode": "auto"}}"#;
    for (user, is_wrong) in [(by_api, false), (decision, true), (unset, true)] {
        let (_dir, sources) = checkout(user, None);
        let diagnosis = diagnose(&sources);
        let error = super::super::load(&sources, None).err();
        assert_eq!(error.is_some(), is_wrong, "{user}: {error:?}");
        assert_eq!(diagnosis.errors.first(), error.as_ref(), "{user}");
    }
}

#[test]
fn a_missing_user_file_and_no_model_are_reported_without_inventing_one() {
    let (dir, mut sources) = checkout("{}", None);
    sources.user_config = Some(dir.path().join("absent.json"));

    let diagnosis = diagnose(&sources);

    assert!(matches!(
        diagnosis.layers[0].state,
        ConfigLayerState::Missing
    ));
    assert!(diagnosis.model.is_none() && diagnosis.roles.is_empty());
    assert!(
        diagnosis
            .errors
            .iter()
            .any(|error| error.problem() == "model is not set"),
        "{:?}",
        diagnosis.errors
    );
}

#[test]
fn a_bad_command_line_override_is_reported_as_an_invalid_layer() {
    let (_dir, sources) = checkout(TWO_PROVIDERS, None);
    let sources = sources.with_override(super::super::Override {
        key: vec!["model".to_owned(), "default".to_owned()],
        value: json!(5),
    });

    let diagnosis = diagnose(&sources);

    assert!(
        diagnosis
            .layers
            .iter()
            .any(|layer| matches!(layer.state, ConfigLayerState::Invalid { .. })),
        "{:?}",
        diagnosis.layers
    );
    assert!(!diagnosis.errors.is_empty());
}

#[test]
fn an_untrusted_root_can_be_told_to_ignore_every_project_key() {
    let (_dir, mut sources) = checkout(TWO_PROVIDERS, Some(r#"{"hello": {"mine": 1, "two": 2}}"#));
    sources.project_config = ProjectConfigPolicy::IgnoreUntrusted;

    let diagnosis = diagnose(&sources);

    let project = diagnosis
        .layers
        .iter()
        .find(|layer| layer.scope == ConfigScope::Project)
        .expect("a project layer");
    assert!(matches!(project.state, ConfigLayerState::SkippedUntrusted));
    assert_eq!(project.skipped_keys, ["hello.mine", "hello.two"]);
    assert_eq!(diagnosis.skipped.len(), 1);
    let settings = diagnosis.settings.expect("settings");
    assert!(!settings.plugins.contains_key("hello"));
}

#[test]
fn a_diagnosis_of_the_users_own_config_names_no_project_layer() {
    for project in [
        "{ not json",
        r#"{"hello": {"mine": 1}, "model": {"default": "main/small"}}"#,
    ] {
        let (_dir, mut sources) = checkout(TWO_PROVIDERS, Some(project));
        sources.project_config = ProjectConfigPolicy::UserOnly;

        let diagnosis = diagnose(&sources);

        let scopes: Vec<_> = diagnosis.layers.iter().map(|layer| layer.scope).collect();
        assert_eq!(scopes, [ConfigScope::User]);
        assert!(diagnosis.errors.is_empty(), "{:?}", diagnosis.errors);
        assert!(diagnosis.skipped.is_empty(), "{:?}", diagnosis.skipped);
        assert_eq!(diagnosis.model.expect("a model").id, "big");
    }
}

#[test]
fn a_trusted_root_has_its_gated_keys_read() {
    let (_dir, sources) = checkout(TWO_PROVIDERS, Some(r#"{"hello": {"mine": 1}}"#));
    let trust = ProjectTrust::resolve(
        &sources.cwd,
        &TrustStore::for_env(&sources.env).expect("a store"),
    )
    .expect("trust state");
    TrustStore::for_env(&sources.env)
        .expect("a store")
        .grant(trust.content())
        .expect("granted");

    let diagnosis = diagnose(&sources);

    assert!(diagnosis.skipped.is_empty(), "{:?}", diagnosis.skipped);
    let settings = diagnosis.settings.expect("settings");
    assert!(
        settings.plugins.contains_key("hello"),
        "{:?}",
        settings.plugins
    );
}

#[test]
fn a_trust_store_that_cannot_be_read_skips_the_project_and_says_why() {
    let (dir, sources) = checkout(TWO_PROVIDERS, Some(r#"{"hello": {"mine": 1}}"#));
    fs::create_dir_all(dir.path().join(".servo")).expect("home");
    let store = TrustStore::for_env(&sources.env).expect("a store");
    fs::write(store.path(), "{ not json").expect("write");

    let diagnosis = diagnose(&sources);

    assert!(!diagnosis.errors.is_empty());
    let project = diagnosis
        .layers
        .iter()
        .find(|layer| layer.scope == ConfigScope::Project)
        .expect("a project layer");
    assert!(matches!(project.state, ConfigLayerState::SkippedUntrusted));
    assert_eq!(project.skipped_keys, ["hello.mine"]);
}

#[test]
fn a_project_layer_that_weakens_the_sandbox_is_marked_invalid_and_not_merged() {
    let (_dir, sources) = checkout(
        r#"{"providers": {"main": {"base_url": "https://main.test", "api_key_env": "K"}},
            "model": {"default": "main/big"}, "sandbox": {"mode": "macos"}}"#,
        Some(r#"{"sandbox": {"mode": "none"}}"#),
    );

    let diagnosis = diagnose(&sources);

    let project = diagnosis
        .layers
        .iter()
        .find(|layer| layer.scope == ConfigScope::Project)
        .expect("a project layer");
    assert!(
        matches!(&project.state, ConfigLayerState::Invalid { problem, .. }
            if problem.contains("weakens the sandbox")),
        "{:?}",
        project.state
    );
    assert_eq!(
        diagnosis.settings.expect("settings").sandbox_mode,
        "macos",
        "the refused layer changes nothing"
    );
}

#[test]
fn a_role_on_another_provider_with_no_usable_endpoint_is_reported_without_a_key() {
    let (_dir, sources) = checkout(
        r#"{"providers": {
                "main": {"base_url": "https://main.test", "api_key_env": "K"},
                "bare": {"api_key_env": "K"}},
            "model": {"default": "main/big", "summarizer": "bare/small"}}"#,
        None,
    );

    let diagnosis = diagnose(&sources);

    assert!(
        diagnosis.errors.iter().any(|error| error.problem()
            == "model.summarizer: provider bare has no base_url"
            && !error.hint().contains("SERVO_BASE_URL")),
        "{:?}",
        diagnosis.errors
    );
    let summarizer = diagnosis
        .roles
        .iter()
        .find(|role| role.role == "summarizer")
        .expect("listed");
    assert_eq!(summarizer.key, None);
}
