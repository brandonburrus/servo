//! `packages`, read and written without the rest of the config.
//!
//! A session needs these settings before its plugins register, and checking a whole config
//! registers plugins, so this reads the owner's own file and `-c` alone.

use serde_json::{Map, Value, json};

use super::Sources;
use super::edit::{set_user_key_if, unset_user_key_if};
use super::error::ConfigError;
use super::experimental::{ROOT, UNRELEASED};
use super::extract::extract_packages;
use super::files::{self, ConfigEdit, Origins};
use super::load::insert_at;
use crate::packages::PackagesConfig;

const PACKAGES: &str = "packages";

/// Where the owner writes the `packages` settings, as a key.
#[must_use]
pub fn packages_key() -> String {
    key(&[]).join(".")
}

fn key(below: &[&str]) -> Vec<String> {
    let unreleased = UNRELEASED.contains(&&[PACKAGES][..]);
    unreleased
        .then_some(ROOT)
        .into_iter()
        .chain([PACKAGES])
        .chain(below.iter().copied())
        .map(str::to_owned)
        .collect()
}

/// The `packages` settings of the owner.
///
/// # Errors
///
/// The user config cannot be read, or one of these settings is wrong.
pub fn load_packages_config(sources: &Sources) -> Result<PackagesConfig, ConfigError> {
    let mut merged = settings_of(&Value::Null);
    for path in sources.user_files() {
        if let Some(file) = files::parse_file(&path)? {
            files::merge(&mut merged, settings_of(&file));
        }
    }
    let mut given = Value::Object(Map::new());
    for overriding in &sources.overrides {
        insert_at(&mut given, &overriding.key, overriding.value.clone());
    }
    files::merge(&mut merged, settings_of(&given));
    extract_packages(&json!({ PACKAGES: merged }), &Origins::new())
}

/// The block at the root of `file` over the one under `experimental`.
fn settings_of(file: &Value) -> Value {
    let block = |file: &Value| match file.get(PACKAGES) {
        Some(Value::Object(block)) => Value::Object(block.clone()),
        _ => Value::Object(Map::new()),
    };
    let mut merged = file.get(ROOT).map_or_else(|| json!({}), block);
    files::merge(&mut merged, block(file));
    merged
}

/// Turn the package `name` off or on in the user config.
///
/// # Errors
///
/// The file cannot be read or written.
pub fn set_package_disabled(
    sources: &Sources,
    name: &str,
    disabled: bool,
) -> Result<ConfigEdit, ConfigError> {
    let key = key(&["overrides", name, "disabled"]);
    match disabled {
        true => set_user_key_if(sources, &key, &Value::Bool(true), |_| Ok(())),
        false => unset_user_key_if(sources, &key, |_| Ok(())),
    }
}

/// Give the programs of the package `name` the variable `variable` of the environment.
///
/// # Errors
///
/// The file cannot be read or written.
pub fn grant_to_package(
    sources: &Sources,
    name: &str,
    variable: &str,
) -> Result<ConfigEdit, ConfigError> {
    let key = key(&["overrides", name, "env", variable]);
    set_user_key_if(sources, &key, &json!({ "env": variable }), |_| Ok(()))
}

/// Take the settings of the package `name` out of the user config, so that another one of
/// that name does not get what this one was given.
///
/// # Errors
///
/// The file cannot be read or written.
pub fn forget_package(sources: &Sources, name: &str) -> Result<ConfigEdit, ConfigError> {
    unset_user_key_if(sources, &key(&["overrides", name]), |_| Ok(()))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::packages::Grant;

    fn sources(dir: &tempfile::TempDir) -> Sources {
        let mut sources = Sources::new(dir.path().join("work"));
        sources.user_config = Some(dir.path().join("config.json"));
        sources
    }

    #[test]
    fn a_package_is_turned_off_and_on_and_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let sources = sources(&dir);
        assert_eq!(
            load_packages_config(&sources).unwrap(),
            PackagesConfig::default()
        );

        assert!(set_package_disabled(&sources, "a.b", true).unwrap().changed);
        assert!(load_packages_config(&sources).unwrap().is_disabled("a.b"));
        assert!(
            set_package_disabled(&sources, "a.b", false)
                .unwrap()
                .changed
        );
        assert!(!load_packages_config(&sources).unwrap().is_disabled("a.b"));

        grant_to_package(&sources, "a.b", "TOKEN").unwrap();
        let config = load_packages_config(&sources).unwrap();
        assert_eq!(
            config.overrides["a.b"].env["TOKEN"],
            Grant::Env("TOKEN".to_owned())
        );
        super::super::LoadedConfig::read(&sources).expect("what is written is a config");

        forget_package(&sources, "a.b").unwrap();
        assert!(load_packages_config(&sources).unwrap().overrides.is_empty());
    }

    #[test]
    fn the_root_wins_and_a_flag_wins_over_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut sources = sources(&dir);
        let off = |disabled: bool| json!({ "overrides": { "a": { "disabled": disabled } } });
        let file = json!({ "experimental": { "packages": off(true) }, "packages": off(false) });
        fs::write(sources.user_config.as_ref().unwrap(), file.to_string()).unwrap();
        assert!(!load_packages_config(&sources).unwrap().is_disabled("a"));
        sources.overrides = vec![super::super::Override {
            key: key(&["overrides", "a", "disabled"]),
            value: Value::Bool(true),
        }];
        assert!(load_packages_config(&sources).unwrap().is_disabled("a"));
    }

    #[test]
    fn a_wrong_setting_names_its_key() {
        let dir = tempfile::tempdir().unwrap();
        let sources = sources(&dir);
        let file =
            json!({ "experimental": { "packages": { "overrides": { "a": { "env": 1 } } } } });
        fs::write(sources.user_config.as_ref().unwrap(), file.to_string()).unwrap();
        let error = load_packages_config(&sources).unwrap_err();
        assert!(
            error
                .problem()
                .contains("packages.overrides.a.env must be an object")
        );
    }
}
