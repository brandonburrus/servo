//! Finding, reading, and merging the files that make up the config layers.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::error::ConfigError;
use super::schema;

/// The file name a project uses, at the repository root and in any directory
/// between it and the working directory.
pub(super) const PROJECT_FILE: &str = ".servo.json";

/// Where the user layer lives.
///
/// `SERVO_CONFIG` replaces the whole path; `SERVO_HOME` replaces `~/.servo`. An
/// empty value counts as unset, because an empty variable from a shell script is
/// almost never meant literally.
pub(super) fn user_config_path(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    fn value<'a>(env: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
        env.get(name).map(String::as_str).filter(|v| !v.is_empty())
    }

    if let Some(path) = value(env, "SERVO_CONFIG") {
        return Some(PathBuf::from(path));
    }
    servo_home(env).map(|home| home.join("config.json"))
}

/// The directory servo keeps its own state in: sessions, and the default config.
///
/// `SERVO_HOME` replaces it; an empty value counts as unset, as it does for the
/// config path, so the two never disagree about which home is in use.
pub(super) fn servo_home(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    let value = |name: &str| env.get(name).map(String::as_str).filter(|v| !v.is_empty());
    if let Some(home) = value("SERVO_HOME") {
        return Some(PathBuf::from(home));
    }
    value("HOME").map(|home| PathBuf::from(home).join(".servo"))
}

/// Every project file from the repository root down to `cwd`, in that order.
///
/// Nearer files win because they are merged later. Outside a repository only the
/// working directory is checked, so running `servo` in `/tmp` does not pick up a
/// file from an unrelated ancestor.
pub(super) fn project_files(cwd: &Path) -> Vec<PathBuf> {
    let dirs = match repository_root(cwd) {
        Some(root) => {
            let mut chain: Vec<PathBuf> = cwd
                .ancestors()
                .take_while(|dir| *dir != root.as_path())
                .map(Path::to_path_buf)
                .collect();
            chain.push(root);
            chain.reverse();
            chain
        }
        None => vec![cwd.to_path_buf()],
    };
    dirs.into_iter()
        .map(|dir| dir.join(PROJECT_FILE))
        .filter(|path| path.is_file())
        .collect()
}

/// The nearest ancestor holding `.git`.
///
/// A worktree's `.git` is a file rather than a directory, so existence is the test.
fn repository_root(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Read and validate one layer. A missing file is not an error: every layer is
/// optional, and the required keys are checked once after all of them merge.
pub(super) fn read_layer(path: &Path, is_project: bool) -> Result<Option<Value>, ConfigError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(ConfigError::file(
                path,
                format!("could not be read: {error}"),
                "check the file's permissions",
            ));
        }
    };
    let value: Value = serde_json::from_str(&text).map_err(|error| {
        ConfigError::file(
            path,
            format!("is not valid JSON: {error}"),
            "fix the syntax at the line and column above",
        )
    })?;
    if !value.is_object() {
        return Err(ConfigError::file(
            path,
            "must hold a JSON object at the top level",
            "wrap the settings in `{ }`",
        ));
    }
    schema::check_layer(&value, path, is_project)?;
    Ok(Some(value))
}

/// Merge `layer` into `base`: objects merge key by key, everything else replaces.
///
/// Replacing rather than appending is what makes a nearer file able to shrink an
/// array such as `bash.env_strip` instead of only extending it.
pub(super) fn merge(base: &mut Value, layer: Value) {
    match (base, layer) {
        (Value::Object(base), Value::Object(layer)) => {
            for (key, value) in layer {
                match base.get_mut(&key) {
                    Some(existing) => merge(existing, value),
                    None => {
                        base.insert(key, value);
                    }
                }
            }
        }
        (base, layer) => *base = layer,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    /// A temporary directory holding `files`, with every parent created.
    fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        for (path, contents) in files {
            let path = dir.path().join(path);
            fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
            fs::write(&path, contents).expect("write");
        }
        dir
    }

    #[test]
    fn servo_config_replaces_the_whole_path() {
        assert_eq!(
            user_config_path(&env(&[
                ("SERVO_CONFIG", "/etc/servo.json"),
                ("SERVO_HOME", "/opt/servo"),
                ("HOME", "/home/u"),
            ])),
            Some(PathBuf::from("/etc/servo.json"))
        );
    }

    #[test]
    fn servo_home_replaces_the_default_directory() {
        assert_eq!(
            user_config_path(&env(&[("SERVO_HOME", "/opt/servo"), ("HOME", "/home/u")])),
            Some(PathBuf::from("/opt/servo/config.json"))
        );
        assert_eq!(
            user_config_path(&env(&[("HOME", "/home/u")])),
            Some(PathBuf::from("/home/u/.servo/config.json"))
        );
    }

    #[test]
    fn an_empty_variable_counts_as_unset() {
        assert_eq!(
            user_config_path(&env(&[("SERVO_CONFIG", ""), ("HOME", "/home/u")])),
            Some(PathBuf::from("/home/u/.servo/config.json"))
        );
        assert_eq!(user_config_path(&env(&[("SERVO_CONFIG", "")])), None);
    }

    #[test]
    fn project_files_are_ordered_root_down_to_cwd() {
        let dir = tree(&[
            (".git/HEAD", ""),
            (".servo.json", "{}"),
            ("sub/.servo.json", "{}"),
            ("sub/deeper/.servo.json", "{}"),
        ]);
        let cwd = dir.path().join("sub/deeper");
        assert_eq!(
            project_files(&cwd),
            vec![
                dir.path().join(".servo.json"),
                dir.path().join("sub/.servo.json"),
                cwd.join(".servo.json"),
            ]
        );
    }

    #[test]
    fn a_directory_without_a_file_is_skipped() {
        let dir = tree(&[(".git/HEAD", ""), ("sub/.servo.json", "{}")]);
        assert_eq!(
            project_files(&dir.path().join("sub")),
            vec![dir.path().join("sub/.servo.json")]
        );
    }

    #[test]
    fn a_worktree_git_file_still_marks_the_root() {
        let dir = tree(&[
            (".git", "gitdir: /elsewhere/.git/worktrees/x\n"),
            (".servo.json", "{}"),
            ("crate/.servo.json", "{}"),
        ]);
        assert_eq!(
            project_files(&dir.path().join("crate")),
            vec![
                dir.path().join(".servo.json"),
                dir.path().join("crate/.servo.json"),
            ]
        );
    }

    #[test]
    fn outside_a_repository_only_the_cwd_is_checked() {
        let dir = tree(&[(".servo.json", "{}"), ("sub/.servo.json", "{}")]);
        // Give the working directory a parent that is not a repository, and no
        // `.git` anywhere above it.
        let cwd = dir.path().join("sub");
        let found = project_files(&cwd);
        assert_eq!(found, vec![cwd.join(".servo.json")]);
    }

    #[test]
    fn a_missing_layer_is_not_an_error() {
        let dir = tree(&[]);
        assert_eq!(
            read_layer(&dir.path().join("config.json"), false).expect("absent is fine"),
            None
        );
    }

    #[test]
    fn a_syntax_error_names_the_file_and_the_position() {
        let dir = tree(&[("config.json", "{ \"model\": }")]);
        let error = read_layer(&dir.path().join("config.json"), false).expect_err("bad json");
        assert!(
            error.problem().starts_with("is not valid JSON"),
            "{}",
            error.problem()
        );
        assert!(error.problem().contains("line"), "{}", error.problem());
        assert_eq!(
            error.source(),
            Some(dir.path().join("config.json").to_string_lossy().as_ref())
        );
    }

    #[test]
    fn a_non_object_file_is_rejected() {
        let dir = tree(&[("config.json", "[1, 2]")]);
        let error = read_layer(&dir.path().join("config.json"), false).expect_err("an array");
        assert_eq!(error.problem(), "must hold a JSON object at the top level");
    }

    #[test]
    fn objects_merge_key_by_key_and_arrays_replace() {
        let mut base = json!({
            "model": "a",
            "providers": { "one": { "base_url": "u1", "api_key_env": "K1" } },
            "bash": { "env_strip": ["A", "B"] }
        });
        merge(
            &mut base,
            json!({
                "model": "b",
                "providers": { "one": { "api_key_env": "K2" }, "two": {} },
                "bash": { "env_strip": ["C"] }
            }),
        );
        assert_eq!(
            base,
            json!({
                "model": "b",
                "providers": {
                    "one": { "base_url": "u1", "api_key_env": "K2" },
                    "two": {}
                },
                "bash": { "env_strip": ["C"] }
            })
        );
    }

    /// A path that cannot be read at all is an error naming the file, rather than
    /// the silence a missing file gets.
    #[test]
    fn a_file_that_cannot_be_read_says_which_file_it_was() {
        let dir = tree(&[("config.json", "{}")]);
        let path = dir.path().join("config.json");
        fs::remove_file(&path).expect("the file goes away");
        fs::create_dir(&path).expect("a directory takes its place");

        let error = read_layer(&path, false).expect_err("a directory is not a config file");
        assert!(
            error.problem().starts_with("could not be read"),
            "{}",
            error.problem()
        );
        assert_eq!(
            error.source(),
            Some(path.to_string_lossy().as_ref()),
            "the message names the file"
        );
    }
}
