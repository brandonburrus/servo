//! Finding, reading, and merging the files that make up the config layers.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use jsonc_parser::{JsonValue, ParseOptions, parse_to_value};
use serde_json::{Map, Number, Value};

use super::error::ConfigError;
use super::schema;

/// The file name a project uses, at the repository root and in any directory
/// between it and the working directory.
pub(super) const PROJECT_FILE: &str = ".servo.json";

/// The path segments of a value, keyed by JSON property names rather than dotted
/// strings so an id containing a dot is still one segment.
pub(super) type KeyPath = Vec<String>;

/// The source file each merged key came from, plus the first file that introduced
/// an object block.
pub(super) type Origins = BTreeMap<KeyPath, PathBuf>;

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

/// The dedicated user keybind file. No project-level file exists in this design.
#[allow(dead_code)]
pub(super) fn user_keybinds_path(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    servo_home(env).map(|home| home.join("keybinds.json"))
}

/// The directory user theme files live in.
#[allow(dead_code)]
pub(super) fn user_themes_dir(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    servo_home(env).map(|home| home.join("themes"))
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
pub(super) fn repository_root(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Parse JSONC: comments and trailing commas are allowed; every other JSON5
/// extension (single quotes, bare property names, missing commas, hex, unary
/// plus, bare decimals, non-finite numbers, extended escapes) is refused.
fn parse_jsonc(text: &str) -> Result<Option<Value>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let options = ParseOptions {
        allow_comments: true,
        allow_loose_object_property_names: false,
        allow_trailing_commas: true,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_non_finite_numbers: false,
        allow_extended_string_escapes: false,
    };
    let value = parse_to_value(text, &options).map_err(|error| error.to_string())?;
    value.map(convert).transpose()
}

fn convert(value: JsonValue<'_>) -> Result<Value, String> {
    Ok(match value {
        JsonValue::String(text) => Value::String(text.into_owned()),
        JsonValue::Number(text) => Value::Number(
            Number::from_str(text).map_err(|error| format!("invalid number `{text}`: {error}"))?,
        ),
        JsonValue::Boolean(value) => Value::Bool(value),
        JsonValue::Null => Value::Null,
        JsonValue::Array(values) => Value::Array(
            values
                .into_iter()
                .map(convert)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        JsonValue::Object(properties) => {
            let mut map = Map::new();
            for (key, value) in properties {
                map.insert(key.into_owned(), convert(value)?);
            }
            Value::Object(map)
        }
    })
}

/// Record the origin of every key in `value`, including object blocks.
fn collect_origins(value: &Value, path: &mut KeyPath, origin: &Path, out: &mut Origins) {
    if let Value::Object(map) = value {
        for (key, child) in map {
            path.push(key.clone());
            out.insert(path.clone(), origin.to_path_buf());
            collect_origins(child, path, origin, out);
            path.pop();
        }
    }
}

/// Read and validate one layer. A missing file is not an error: every layer is
/// optional, and the required keys are checked once after all of them merge.
///
/// The returned origins map each key path to the file that supplied that layer's
/// value. A comments-only file is an empty settings object.
pub(super) fn read_layer(
    path: &Path,
    is_project: bool,
) -> Result<Option<(Value, Origins)>, ConfigError> {
    let Some(value) = parse_file(path)? else {
        return Ok(None);
    };
    schema::check_layer(&value, path, is_project)?;
    let mut origins = Origins::new();
    collect_origins(&value, &mut Vec::new(), path, &mut origins);
    Ok(Some((value, origins)))
}

/// A parsed project layer whose trust-gated keys have not been accepted yet.
pub(super) struct ProjectLayer {
    pub(super) path: PathBuf,
    pub(super) value: Value,
    pub(super) origins: Origins,
    pub(super) gated: Vec<KeyPath>,
}

/// Parse and security-check a project layer, recording which plugin/built-in
/// keys wait for the project-trust decision.
pub(super) fn read_project_layer(path: &Path) -> Result<Option<ProjectLayer>, ConfigError> {
    let Some(value) = parse_file(path)? else {
        return Ok(None);
    };
    let gated = schema::scan_project(&value, path)?;
    let mut origins = Origins::new();
    collect_origins(&value, &mut Vec::new(), path, &mut origins);
    Ok(Some(ProjectLayer {
        path: path.to_path_buf(),
        value,
        origins,
        gated,
    }))
}

/// Drop every gated plugin/built-in block from a project layer.
pub(super) fn strip_gated(layer: &mut ProjectLayer) {
    let Some(root) = layer.value.as_object_mut() else {
        return;
    };
    let mut roots: Vec<String> = Vec::new();
    for path in &layer.gated {
        let Some(id) = path.first() else {
            continue;
        };
        if !roots.contains(id) {
            roots.push(id.clone());
        }
    }
    for id in roots {
        root.remove(&id);
        remove_origins(&mut layer.origins, std::slice::from_ref(&id));
    }
}

fn parse_file(path: &Path) -> Result<Option<Value>, ConfigError> {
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
    let parsed = parse_jsonc(&text).map_err(|error| {
        ConfigError::file(
            path,
            format!("is not valid JSONC: {error}"),
            "fix the syntax at the line and column above",
        )
    })?;
    let value = parsed.unwrap_or_else(|| Value::Object(Map::new()));
    if !value.is_object() {
        return Err(ConfigError::file(
            path,
            "must hold a JSON object at the top level",
            "wrap the settings in `{ }`",
        ));
    }
    Ok(Some(value))
}

fn remove_origins(origins: &mut Origins, prefix: &[String]) {
    origins.retain(|path, _| path.len() < prefix.len() || path[..prefix.len()] != *prefix);
}

fn copy_origins(layer: &Origins, prefix: &[String], into: &mut Origins, base: &mut KeyPath) {
    for (path, origin) in layer {
        if path.len() >= prefix.len() && path[..prefix.len()] == *prefix {
            base.clear();
            base.extend(prefix.iter().cloned());
            base.extend(path[prefix.len()..].iter().cloned());
            into.insert(base.clone(), origin.clone());
        }
    }
}

fn merge_at(
    base: &mut Value,
    layer: Value,
    origins: &mut Origins,
    layer_origins: &Origins,
    prefix: &[String],
) {
    match (base, layer) {
        (Value::Object(base), Value::Object(layer)) => {
            for (key, value) in layer {
                let mut path = prefix.to_vec();
                path.push(key.clone());
                match base.get_mut(&key) {
                    Some(existing) if existing.is_object() && value.is_object() => {
                        merge_at(existing, value, origins, layer_origins, &path);
                    }
                    Some(existing) => {
                        remove_origins(origins, &path);
                        *existing = value;
                        let mut scratch = Vec::new();
                        copy_origins(layer_origins, &path, origins, &mut scratch);
                    }
                    None => {
                        let mut scratch = Vec::new();
                        copy_origins(layer_origins, &path, origins, &mut scratch);
                        base.insert(key, value);
                    }
                }
            }
        }
        (base, layer) => {
            remove_origins(origins, prefix);
            *base = layer;
            let mut scratch = Vec::new();
            copy_origins(layer_origins, prefix, origins, &mut scratch);
        }
    }
}

/// Merge `layer` into `base`: objects merge key by key, everything else replaces.
///
/// Replacing rather than appending is what makes a nearer file able to shrink an
/// array such as `bash.env_strip` instead of only extending it.
#[cfg(test)]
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

/// [`merge`], also maintaining each key's winning source and each object block's
/// first origin.
pub(super) fn merge_origins(
    base: &mut Value,
    layer: Value,
    origins: &mut Origins,
    layer_origins: &Origins,
) {
    merge_at(base, layer, origins, layer_origins, &[]);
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
        assert_eq!(
            user_keybinds_path(&env(&[("HOME", "/home/u")])),
            Some(PathBuf::from("/home/u/.servo/keybinds.json"))
        );
        assert_eq!(
            user_themes_dir(&env(&[("SERVO_HOME", "/opt/servo"), ("HOME", "/home/u")])),
            Some(PathBuf::from("/opt/servo/themes"))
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
            error.problem().starts_with("is not valid JSONC"),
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
    fn comments_and_trailing_commas_parse_as_jsonc() {
        let dir = tree(&[(
            "config.json",
            "\u{feff}{\n// a line comment\n\"model\": {\"default\": \"openai/gpt-5\"}, /* block */\n}\n",
        )]);
        let (value, origins) = read_layer(&dir.path().join("config.json"), false)
            .expect("jsonc")
            .expect("a layer");
        assert_eq!(value, json!({ "model": { "default": "openai/gpt-5" } }));
        assert_eq!(
            origins.get(&vec!["model".into(), "default".into()]),
            Some(&dir.path().join("config.json"))
        );
    }

    #[test]
    fn a_comments_only_layer_is_empty_settings() {
        let dir = tree(&[("config.json", "// nothing yet\n")]);
        let (value, _) = read_layer(&dir.path().join("config.json"), false)
            .expect("comment only")
            .expect("a layer");
        assert_eq!(value, json!({}));
    }

    #[test]
    fn loose_json5_extensions_are_refused() {
        for text in [
            "{model: 'x'}",
            "{\"a\": 0x10}",
            "{\"a\": .5}",
            "{\"a\": +1}",
        ] {
            assert!(parse_jsonc(text).is_err(), "accepted {text}");
        }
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

    #[test]
    fn provenance_keeps_the_first_block_origin_and_the_winning_leaf() {
        let mut base = json!({});
        let mut origins = Origins::new();
        let first = PathBuf::from("user.json");
        let mut layer_origins = Origins::new();
        let value =
            json!({ "providers": { "openai": { "base_url": "u", "headers": { "a": "1" } } } });
        collect_origins(&value, &mut Vec::new(), &first, &mut layer_origins);
        merge_origins(&mut base, value, &mut origins, &layer_origins);

        let second = PathBuf::from("project.json");
        let mut layer_origins = Origins::new();
        let value = json!({ "providers": { "openai": { "headers": ["replaced"] } } });
        collect_origins(&value, &mut Vec::new(), &second, &mut layer_origins);
        merge_origins(&mut base, value, &mut origins, &layer_origins);

        let provider = vec!["providers".into(), "openai".into()];
        assert_eq!(origins.get(&provider), Some(&first));
        assert_eq!(
            origins.get(&vec![
                "providers".into(),
                "openai".into(),
                "base_url".into()
            ]),
            Some(&first)
        );
        assert_eq!(
            origins.get(&vec!["providers".into(), "openai".into(), "headers".into()]),
            Some(&second)
        );
        assert_eq!(
            origins.get(&vec![
                "providers".into(),
                "openai".into(),
                "headers".into(),
                "a".into()
            ]),
            None
        );
    }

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
