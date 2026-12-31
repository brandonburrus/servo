//! `packages`, read and written without the rest of the config.
//!
//! A session needs these settings before its plugins register, and checking a whole config
//! registers plugins, so this reads the owner's own file and `-c` alone.

use serde_json::{Map, Value, json};

use super::Sources;
use super::edit::{set_user_key_if, unset_user_key_if};
use super::error::ConfigError;
use super::experimental::{ROOT, placed_path};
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
    placed_path(&[&[PACKAGES], below].concat())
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

/// The block at the root of `file` over what this build takes of the one under `experimental`,
/// as every other read of the config has it.
fn settings_of(file: &Value) -> Value {
    let block = |file: &Value| match file.get(PACKAGES) {
        Some(Value::Object(block)) => Value::Object(block.clone()),
        _ => Value::Object(Map::new()),
    };
    let mut merged = file
        .get(ROOT)
        .map_or_else(|| json!({}), |file| taken(block(file)));
    files::merge(&mut merged, block(file));
    merged
}

/// `block` without the settings that this build cannot read.
fn taken(mut block: Value) -> Value {
    while let Err((key, _)) = PackagesConfig::read(&block) {
        let (last, folders) = key.split_last().expect("a setting has a name");
        let folder = folders
            .iter()
            .try_fold(&mut block, |folder, name| folder.get_mut(name));
        let removed = folder
            .and_then(Value::as_object_mut)
            .and_then(|folder| folder.remove(last));
        if removed.is_none() {
            return json!({});
        }
    }
    block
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
    let value = disabled.then_some(Value::Bool(true));
    change_package(sources, name, &["disabled"], value.as_ref())
}

/// Set the key `below` the settings of the package `name` to `value`, or take it out.
///
/// # Errors
///
/// The file cannot be read or written, or the setting cannot have that value.
pub fn change_package(
    sources: &Sources,
    name: &str,
    below: &[&str],
    value: Option<&Value>,
) -> Result<ConfigEdit, ConfigError> {
    let path = [&["overrides", name], below].concat();
    let key = key(&path);
    match value {
        Some(value) => {
            // By itself, because a wrong one in the file is only passed over.
            let path = [&[PACKAGES], &path[..]].concat();
            let path: Vec<String> = path.into_iter().map(str::to_owned).collect();
            let mut setting = json!({});
            insert_at(&mut setting, &path, value.clone());
            extract_packages(&setting, &Origins::new())?;
            set_user_key_if(sources, &key, value, |_| Ok(()))
        }
        None => unset_user_key_if(sources, &key, |_| Ok(())),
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
    let value = json!({ "env": variable });
    change_package(sources, name, &["env", variable], Some(&value))
}

/// Take the settings of the package `name` out of the user config, so that another one of
/// that name does not get what this one was given.
///
/// # Errors
///
/// The file cannot be read or written.
pub fn forget_package(sources: &Sources, name: &str) -> Result<ConfigEdit, ConfigError> {
    // Both places apply, so what is left in either would be the next one's.
    let released = [PACKAGES, "overrides", name].map(str::to_owned).to_vec();
    let below_experimental = [&[ROOT.to_owned()], &released[..]].concat();
    let other = unset_user_key_if(sources, &below_experimental, |_| Ok(()))?;
    let edit = unset_user_key_if(sources, &released, |_| Ok(()))?;
    Ok(ConfigEdit {
        changed: edit.changed || other.changed,
        ..edit
    })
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

        change_package(&sources, "a.b", &["auto_update"], Some(&json!(true))).unwrap();
        change_package(&sources, "a.b", &["min_age_days"], Some(&json!(3))).unwrap();
        let config = load_packages_config(&sources).unwrap();
        assert!(config.updates_by_itself("a.b"));
        assert_eq!(config.min_age_days("a.b"), 3);
        super::super::LoadedConfig::read(&sources).expect("each is written where it works");

        assert!(forget_package(&sources, "a.b").unwrap().changed);
        assert!(load_packages_config(&sources).unwrap().overrides.is_empty());
    }

    #[test]
    fn a_setting_of_a_later_build_is_left_out_and_the_rest_applies() {
        let dir = tempfile::tempdir().unwrap();
        let sources = sources(&dir);
        let file = dir.path().join("config.json");
        let packages = json!({
            "auto_update": "weekly",
            "min_age_days": 3,
            "overrides": { "a": { "disabled": true, "env": { "PLUGIN_ROOT": "x", "TOKEN": "y" } } },
        });
        let text = json!({ "experimental": { "packages": packages } }).to_string();
        fs::write(&file, text).unwrap();
        let config = load_packages_config(&sources).unwrap();
        assert!(!config.auto_update && config.is_disabled("a"));
        assert_eq!(config.min_age_days, 3);
        assert_eq!(config.overrides["a"].env.len(), 1);

        let wrong = json!("weekly");
        change_package(&sources, "a", &["auto_update"], Some(&wrong)).unwrap_err();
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
        let file = json!({ "packages": { "overrides": { "a": { "env": 1 } } } });
        fs::write(sources.user_config.as_ref().unwrap(), file.to_string()).unwrap();
        let error = load_packages_config(&sources).unwrap_err();
        assert!(
            error
                .problem()
                .contains("packages.overrides.a.env must be an object")
        );
    }
}
