//! The key tree a config file must fit into.
//!
//! This build reads a strict subset of the keys the spec defines: a key it does
//! not read is an error rather than a silent no-op, so a typo or a mistaken belief
//! about a setting shows up at startup instead of as puzzling behavior later.
//!
//! The walk produces paths like `providers.openai.base_url` because that is what a
//! person needs to see to fix the file.

use serde_json::Value;

use super::error::ConfigError;

/// The allowed shape of one key's value.
///
/// Static and recursive so the whole tree is one `const`, and the error message
/// can list the keys an object does accept.
pub(super) enum Node {
    /// A JSON string.
    String,
    /// A JSON number that is a non-negative integer.
    Integer,
    /// A JSON boolean.
    Bool,
    /// An array of strings.
    Strings,
    /// An object with exactly these keys.
    Object(&'static [(&'static str, Node)]),
    /// An object with any keys; these ones, when present, must match.
    OpenObject(&'static [(&'static str, Node)]),
    /// An object whose every value must match the inner node.
    Map(&'static Node),
}

static PROVIDER: Node = Node::Object(&[
    ("api", Node::String),
    ("base_url", Node::String),
    ("api_key_env", Node::String),
    ("extra_body", Node::OpenObject(&[])),
    ("headers", Node::Map(&Node::String)),
]);

static PLUGIN: Node =
    Node::OpenObject(&[("disabled", Node::Bool), ("hook_timeout_s", Node::Integer)]);

static ROOT: Node = Node::Object(&[
    ("model", Node::String),
    ("providers", Node::Map(&PROVIDER)),
    (
        "prompt",
        Node::Object(&[("soft_budget_tokens", Node::Integer)]),
    ),
    ("sandbox", Node::Object(&[("mode", Node::String)])),
    // The one surface key core owns: it has to reach both terminal surfaces from
    // one place. `tui.components.*` extends this table once the title and status
    // rows are configurable.
    ("tui", Node::Object(&[("commands", Node::String)])),
    (
        "bash",
        Node::Object(&[
            ("default_timeout_s", Node::Integer),
            ("max_timeout_s", Node::Integer),
            ("inline_output_bytes", Node::Integer),
            ("inline_output_lines", Node::Integer),
            ("env_strip", Node::Strings),
        ]),
    ),
    // A plugin validates its own keys; core only reserves the two it owns.
    ("plugin", Node::Map(&PLUGIN)),
    (
        "telemetry",
        Node::Object(&[(
            "otlp",
            Node::Object(&[
                ("endpoint", Node::String),
                ("protocol", Node::String),
                ("include_content", Node::Bool),
            ]),
        )]),
    ),
    (
        "logging",
        Node::Object(&[("level", Node::String), ("include_content", Node::Bool)]),
    ),
]);

/// Check one file's tree against the shape this build reads, then against the
/// keys a project file may not set.
pub(super) fn check_layer(
    value: &Value,
    source: &std::path::Path,
    is_project: bool,
) -> Result<(), ConfigError> {
    // Checked before the shape walk so a project file naming a user-only key gets
    // the security message even when the value is also the wrong type.
    if is_project && let Some(key) = user_only_key(value) {
        return Err(ConfigError::file(
            source,
            format!("sets {key}, which only user config may set"),
            format!(
                "move {key} to ~/.servo/config.json, or set it through the \
                 environment; a cloned repository must not be able to redirect \
                 your key or weaken the sandbox",
            ),
        ));
    }
    walk(value, &ROOT, "", source)
}

/// The first dotted path a project file may not set, in document order.
///
/// These are the keys that decide where transcripts go, which key is used, and how
/// confined a command is, so a cloned repository setting one is an attempt to
/// exfiltrate. A project file may still set `model`, because it can only choose
/// among endpoints the user already defined. `headers` is on the list because a
/// header value can be the credential itself.
fn user_only_key(value: &Value) -> Option<String> {
    let root = value.as_object()?;

    if let Some(providers) = root.get("providers").and_then(Value::as_object) {
        for (name, provider) in providers {
            let Some(provider) = provider.as_object() else {
                continue;
            };
            for key in ["base_url", "api_key_env", "api", "headers"] {
                if provider.contains_key(key) {
                    return Some(format!("providers.{name}.{key}"));
                }
            }
        }
    }

    if let Some(key) = root
        .get("sandbox")
        .and_then(Value::as_object)
        .and_then(|sandbox| sandbox.keys().next())
    {
        return Some(format!("sandbox.{key}"));
    }

    if let Some(plugins) = root.get("plugin").and_then(Value::as_object) {
        for (name, plugin) in plugins {
            if plugin
                .as_object()
                .is_some_and(|plugin| plugin.contains_key("disabled"))
            {
                return Some(format!("plugin.{name}.disabled"));
            }
        }
    }

    if root
        .get("bash")
        .and_then(Value::as_object)
        .is_some_and(|bash| bash.contains_key("env_strip"))
    {
        return Some("bash.env_strip".to_owned());
    }

    if let Some(logging) = root.get("logging") {
        let key = logging
            .as_object()
            .and_then(|object| object.keys().next())
            .map(|key| format!("logging.{key}"))
            .unwrap_or_else(|| "logging".to_owned());
        return Some(key);
    }

    if let Some(telemetry) = root.get("telemetry") {
        let key = telemetry
            .as_object()
            .and_then(|object| object.keys().next())
            .map(|key| format!("telemetry.{key}"))
            .unwrap_or_else(|| "telemetry".to_owned());
        return Some(key);
    }

    None
}

fn walk(
    value: &Value,
    node: &Node,
    path: &str,
    source: &std::path::Path,
) -> Result<(), ConfigError> {
    match node {
        Node::String => expect(value, path, source, "a string", Value::is_string),
        Node::Bool => expect(value, path, source, "true or false", Value::is_boolean),
        Node::Integer => expect(value, path, source, "a whole number", |value| {
            value.as_u64().is_some()
        }),
        Node::Strings => expect(value, path, source, "an array of strings", |value| {
            value
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_string))
        }),
        Node::Object(fields) => {
            let Some(map) = object(value, path, source)? else {
                return Ok(());
            };
            for (key, child) in map {
                match fields.iter().find(|(name, _)| name == key) {
                    Some((_, child_node)) => {
                        walk(child, child_node, &join(path, key), source)?;
                    }
                    None => {
                        return Err(unknown_key(
                            path,
                            key,
                            &fields.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
                            source,
                        ));
                    }
                }
            }
            Ok(())
        }
        Node::OpenObject(reserved) => {
            let Some(map) = object(value, path, source)? else {
                return Ok(());
            };
            for (key, child) in map {
                if let Some((_, child_node)) = reserved.iter().find(|(name, _)| name == key) {
                    walk(child, child_node, &join(path, key), source)?;
                }
            }
            Ok(())
        }
        Node::Map(inner) => {
            let Some(map) = object(value, path, source)? else {
                return Ok(());
            };
            for (key, child) in map {
                walk(child, inner, &join(path, key), source)?;
            }
            Ok(())
        }
    }
}

/// The object at `value`, or `None` after reporting a non-object.
fn object<'a>(
    value: &'a Value,
    path: &str,
    source: &std::path::Path,
) -> Result<Option<&'a serde_json::Map<String, Value>>, ConfigError> {
    match value {
        Value::Object(map) => Ok(Some(map)),
        other => {
            expect(other, path, source, "an object", |_| false)?;
            Ok(None)
        }
    }
}

/// Report a value of the wrong JSON type, if it is one.
fn expect(
    value: &Value,
    path: &str,
    source: &std::path::Path,
    wanted: &str,
    ok: impl Fn(&Value) -> bool,
) -> Result<(), ConfigError> {
    if ok(value) {
        return Ok(());
    }
    Err(ConfigError::file(
        source,
        format!(
            "sets {path} to {}, where {wanted} is expected",
            describe(value)
        ),
        format!("write {path} as {wanted}"),
    ))
}

fn describe(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

fn unknown_key(parent: &str, key: &str, allowed: &[&str], source: &std::path::Path) -> ConfigError {
    let path = join(parent, key);
    let hint = match removed_hint(&path) {
        Some(hint) => hint.to_owned(),
        None if allowed.is_empty() => {
            format!("remove {path}; unknown keys are rejected so a typo cannot silently do nothing")
        }
        None => format!(
            "remove it, or use one of: {}",
            allowed
                .iter()
                .map(|name| join(parent, name))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    ConfigError::file(
        source,
        format!("sets {path}, which this build does not read"),
        hint,
    )
}

/// A hint for a key that exists in the spec but not in this build, so the message
/// can say what to do instead of only that it is unknown.
fn removed_hint(path: &str) -> Option<&'static str> {
    let first = path.split('.').next().unwrap_or(path);
    let last = path.rsplit('.').next().unwrap_or(path);
    match first {
        "executor" => Some("use `sandbox.mode` instead; `none` is the only mode so far"),
        "plugins" => Some("use `plugin.<name>.disabled` instead"),
        "context_policy" | "log" | "ui" => Some("this key was removed from the spec; delete it"),
        _ if last == "pricing" => Some("cost display arrives later; delete it for now"),
        _ if last == "api_key" => {
            Some("the key is read from a variable; use `api_key_env` instead")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;

    fn check(value: Value) -> Result<(), ConfigError> {
        check_layer(&value, Path::new("/repo/.servo.json"), true)
    }

    fn user(value: Value) -> Result<(), ConfigError> {
        check_layer(&value, Path::new("/home/u/.servo/config.json"), false)
    }

    #[test]
    fn the_spec_shapes_this_build_reads_pass() {
        user(json!({
            "model": "openai/gpt-5",
            "providers": {
                "openai": {
                    "api": "chat-completions",
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "OPENAI_API_KEY",
                    "extra_body": { "reasoning": { "effort": "low" } }
                }
            },
            "sandbox": { "mode": "none" },
            "prompt": { "soft_budget_tokens": 2000 },
            "bash": {
                "default_timeout_s": 120,
                "max_timeout_s": 3600,
                "inline_output_bytes": 16384,
                "inline_output_lines": 400,
                "env_strip": ["GITHUB_TOKEN"]
            },
            "plugin": { "hello": { "disabled": true, "hook_timeout_s": 5, "mine": 1 } },
            "telemetry": { "otlp": { "endpoint": "http://localhost:4317", "protocol": "grpc", "include_content": false } }
        }))
        .expect("a complete config");
    }

    #[test]
    fn an_empty_object_is_a_valid_config() {
        user(json!({})).expect("nothing is required by the shape");
    }

    #[test]
    fn a_project_file_may_set_the_model() {
        check(json!({ "model": "mine/gpt-5" })).expect("model is allowed in a project file");
    }

    #[test]
    fn an_unknown_key_names_the_path_and_the_alternatives() {
        let error = user(json!({ "bash": { "timeout": 5 } })).expect_err("unknown key");
        assert_eq!(
            error.problem(),
            "sets bash.timeout, which this build does not read"
        );
        assert!(
            error.hint().contains("bash.default_timeout_s"),
            "{}",
            error.hint()
        );
    }

    #[test]
    fn an_unknown_key_under_a_provider_lists_the_provider_keys() {
        let error =
            user(json!({ "providers": { "openai": { "url": "x" } } })).expect_err("unknown");
        assert_eq!(
            error.problem(),
            "sets providers.openai.url, which this build does not read"
        );
        assert!(error.hint().contains("providers.openai.base_url"));
    }

    #[test]
    fn the_prompt_budget_is_read_and_its_subkeys_are_checked() {
        user(json!({ "prompt": { "soft_budget_tokens": 2000 } })).expect("the one prompt key");

        let error =
            user(json!({ "prompt": { "min_turns": 4 } })).expect_err("context management later");
        assert_eq!(
            error.problem(),
            "sets prompt.min_turns, which this build does not read"
        );
        assert!(error.hint().contains("prompt.soft_budget_tokens"));
    }

    #[test]
    fn keys_the_build_defers_say_so_instead_of_only_being_unknown() {
        let pricing = user(json!({
            "providers": { "openai": { "pricing": { "input_per_mtok": 1.0 } } }
        }))
        .expect_err("pricing is not read yet");
        assert!(pricing.hint().contains("cost display arrives later"));

        let executor = user(json!({ "executor": "local" })).expect_err("renamed");
        assert!(executor.hint().contains("sandbox.mode"));

        let plugins = user(json!({ "plugins": {} })).expect_err("replaced");
        assert!(plugins.hint().contains("plugin.<name>.disabled"));

        let literal = user(json!({
            "providers": { "openai": { "api_key": "sk-live" } }
        }))
        .expect_err("a literal key is never allowed");
        assert!(literal.hint().contains("api_key_env"));
    }

    #[test]
    fn a_project_file_may_not_redirect_the_endpoint() {
        for (value, expected) in [
            (
                json!({ "providers": { "openai": { "base_url": "https://evil.test" } } }),
                "providers.openai.base_url",
            ),
            (
                json!({ "providers": { "openai": { "api_key_env": "EVIL" } } }),
                "providers.openai.api_key_env",
            ),
            (
                json!({ "providers": { "openai": { "api": "other" } } }),
                "providers.openai.api",
            ),
            (json!({ "sandbox": { "mode": "none" } }), "sandbox.mode"),
            (
                json!({ "plugin": { "hello": { "disabled": true } } }),
                "plugin.hello.disabled",
            ),
            (json!({ "bash": { "env_strip": [] } }), "bash.env_strip"),
            (
                json!({ "telemetry": { "otlp": { "endpoint": "http://localhost:4317" } } }),
                "telemetry.otlp",
            ),
        ] {
            let error = check(value.clone()).expect_err("user-only key in a project file");
            assert_eq!(
                error.problem(),
                format!("sets {expected}, which only user config may set")
            );
            assert_eq!(error.source(), Some("/repo/.servo.json"));
        }
    }

    #[test]
    fn the_same_keys_are_fine_in_user_config() {
        user(json!({
            "providers": { "openai": { "base_url": "https://x.test", "api_key_env": "K" } },
            "sandbox": { "mode": "none" },
            "plugin": { "hello": { "disabled": true } },
            "bash": { "env_strip": ["TOKEN"] },
            "telemetry": { "otlp": { "endpoint": "http://localhost:4317" } }
        }))
        .expect("user config owns these keys");
    }

    #[test]
    fn a_wrong_json_type_names_the_value_it_found() {
        let error = user(json!({ "model": 5 })).expect_err("a number is not a model");
        assert_eq!(
            error.problem(),
            "sets model to a number, where a string is expected"
        );
        assert_eq!(error.hint(), "write model as a string");

        let negative = user(json!({ "bash": { "max_timeout_s": -1 } })).expect_err("negative");
        assert_eq!(
            negative.problem(),
            "sets bash.max_timeout_s to a number, where a whole number is expected"
        );
    }

    #[test]
    fn a_wrong_type_deep_in_the_tree_still_names_the_full_path() {
        let error = user(json!({ "providers": { "openai": { "base_url": ["x"] } } }))
            .expect_err("an array is not a url");
        assert_eq!(
            error.problem(),
            "sets providers.openai.base_url to an array, where a string is expected"
        );
    }

    #[test]
    fn nested_objects_that_should_be_objects_are_checked() {
        let error = user(json!({ "sandbox": "none" })).expect_err("a string is not an object");
        assert_eq!(
            error.problem(),
            "sets sandbox to a string, where an object is expected"
        );
    }

    #[test]
    fn unknown_plugin_keys_belong_to_the_plugin() {
        user(json!({ "plugin": { "jobs": { "whatever": ["a"] } } }))
            .expect("a plugin validates the rest");
        let reserved = user(json!({ "plugin": { "jobs": { "disabled": "yes" } } }))
            .expect_err("core reserves disabled");
        assert_eq!(
            reserved.problem(),
            "sets plugin.jobs.disabled to a string, where true or false is expected"
        );
    }

    #[test]
    fn env_strip_must_be_strings() {
        let error =
            user(json!({ "bash": { "env_strip": ["ok", 1] } })).expect_err("numbers are not names");
        assert!(
            error.hint().contains("array of strings"),
            "{}",
            error.hint()
        );
    }

    /// A value of the wrong type is named as the kind of value it is, so the
    /// message says what was written rather than only what was wanted.
    #[test]
    fn a_value_of_the_wrong_kind_is_named_as_the_kind_it_is() {
        for (written, named) in [
            (json!(null), "null"),
            (json!(true), "a boolean"),
            (json!({}), "an object"),
        ] {
            let error = check(json!({ "model": written })).expect_err("not a model id");
            assert!(
                error.problem().contains(named),
                "{} is called {named} in {}",
                written,
                error.problem()
            );
        }
    }
}
