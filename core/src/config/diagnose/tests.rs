use std::fs;

use serde_json::json;

use super::*;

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
