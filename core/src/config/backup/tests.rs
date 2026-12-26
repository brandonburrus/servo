use std::fs;

use serde_json::{Value, json};

use super::super::*;
use super::*;

/// A config of three providers and one that decides, with `model`, and `own` as the
/// profiles of the provider `main`.
fn sources(dir: &tempfile::TempDir, model: &Value, own: &Value) -> Sources {
    let work = dir.path().join("work");
    fs::create_dir_all(work.join(".git")).expect("mkdir");
    let config = json!({
        "model": model,
        "providers": {
            "main": {"base_url": "https://main.test/v1", "api_key_env": "K", "models": own},
            "other": {"base_url": "https://other.test/v1", "api_key_env": "OTHER"},
            "third": {"base_url": "https://third.test/v1", "api_key_env": "K"},
            "jev": {
                "base_url": "https://jev.test/v1", "api_key_env": "K", "api": "systemone",
            },
        },
    });
    fs::write(dir.path().join("config.json"), config.to_string()).expect("write");
    Sources::new(work)
        .with_user_config(dir.path().join("config.json"))
        .with_env("K", "sk-test")
        .with_env("SERVO_HOME", dir.path().to_str().expect("text"))
}

fn read(model: &Value, own: &Value) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().expect("temp dir");
    load(&sources(&dir, model, own), None)
}

fn names(models: &[ResolvedModel]) -> Vec<String> {
    let named = |model: &ResolvedModel| format!("{}/{}", model.provider, model.id);
    models.iter().map(named).collect()
}

#[test]
fn a_model_s_own_list_goes_before_the_common_one() {
    let config = read(
        &json!({"default": "main/a", "backup": ["other/x", "third/y"], "backup_switch": "ask"}),
        &json!({"b": {"backup": ["third/z"]}, "c": {"backup": []}, "d": {}}),
    )
    .expect("loads");
    let of = |id| names(config.backups.of("main", id));
    assert_eq!(of("a"), ["other/x", "third/y"]);
    assert_eq!(of("b"), ["third/z"]);
    assert!(of("c").is_empty(), "an empty list means none");
    assert_eq!(of("d"), ["other/x", "third/y"]);
    assert_eq!(config.backups.switch, BackupSwitch::Ask);

    let none = read(&json!({"default": "main/a"}), &json!({})).expect("loads");
    assert_eq!(none.backups, Backups::default());
}

/// The key of `other` is in no variable, which is no reason to refuse to start.
#[test]
fn a_list_that_cannot_work_is_refused_where_it_is_written() {
    for (model, own, said) in [
        (
            json!({"default": "main/a", "backup": ["nowhere/x"]}),
            json!({}),
            "model.backup",
        ),
        (
            json!({"default": "main/a", "backup": ["jev/jev-1.13"]}),
            json!({}),
            "a decision model",
        ),
        (
            json!({"default": "main/a"}),
            json!({"a": {"backup": ["jev/jev-1.13"]}}),
            "providers.main.models.a.backup names jev/jev-1.13",
        ),
        (
            json!({"default": "main/a", "backup_switch": "maybe"}),
            json!({}),
            "model.backup_switch is maybe",
        ),
        (
            json!({"default": "main/a", "backup": "other/x"}),
            json!({}),
            "an array of strings",
        ),
    ] {
        let error = read(&model, &own).expect_err("refused").to_string();
        assert!(error.contains(said), "{error}");
    }
    // A model that only reviews commands may have one.
    let reviewer = json!({"default": "main/a", "permissions": "main/b"});
    read(&reviewer, &json!({"b": {"backup": ["jev/jev-1.13"]}})).expect("loads");
}

#[test]
fn a_project_may_set_none_of_the_keys() {
    for project in [
        json!({"model": {"backup": ["other/x"]}}),
        json!({"model": {"backup_switch": "auto"}}),
        json!({"providers": {"main": {"models": {"a": {"backup": ["other/x"]}}}}}),
    ] {
        let dir = tempfile::tempdir().expect("temp dir");
        let sources = sources(&dir, &json!({"default": "main/a"}), &json!({}));
        fs::write(dir.path().join("work/.servo.json"), project.to_string()).expect("write");
        let error = load(&sources, None).expect_err("refused").to_string();
        assert!(error.contains("backup"), "{error}");
        assert!(error.contains(".servo.json"), "{error}");
    }
}

#[test]
fn the_doctor_looks_at_the_key_of_each_backup() {
    let dir = tempfile::tempdir().expect("temp dir");
    let model = json!({"default": "main/a", "backup": ["main/b", "other/x"]});
    let diagnosis = diagnose(&mut sources(&dir, &model, &json!({})));
    let backups: Vec<_> = diagnosis
        .roles
        .iter()
        .filter(|role| role.role == "backup")
        .map(|role| {
            (
                role.provider.as_str(),
                role.model.as_str(),
                role.key.clone(),
            )
        })
        .collect();
    assert_eq!(
        backups,
        [
            ("main", "b", Some(KeySource::Env("K".to_owned()))),
            ("other", "x", Some(KeySource::Env("OTHER".to_owned()))),
        ]
    );
}

#[test]
fn a_provider_the_environment_defines_can_have_its_own_backup() {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(
        dir.path().join("config.json"),
        r#"{"model": {"default": "local/a", "backup": ["local/b"]}}"#,
    )
    .expect("write");
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("config.json"))
        .with_env("SERVO_BASE_URL", "http://127.0.0.1:1/v1")
        .with_env("SERVO_HOME", dir.path().to_str().expect("text"));
    let config = load(&sources, None).expect("loads");
    assert_eq!(names(config.backups.of("local", "a")), ["local/b"]);
}
