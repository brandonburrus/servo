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

/// The top-level core domains. Anything else at the root is a plugin/built-in
/// entry keyed by plugin id, except the documented legacy roots, which get their
/// own hints before plugin lookup.
pub(crate) const CORE_ROOTS: &[&str] = &[
    "model",
    "providers",
    "budgets",
    "bash",
    "sandbox",
    "tui",
    "experimental",
    "telemetry",
    "logging",
    "trust",
    "permissions",
    "session",
    "theme",
];

/// Removed or renamed roots that get their relocation hint instead of a plugin
/// lookup.
const LEGACY_ROOTS: &[&str] = &["prompt", "log", "reasoning", "keybinds", "executor"];

/// Replaced wrapper forms that get a relocation hint in every config layer.
const WRAPPER_ROOTS: &[&str] = &["plugin", "plugins"];

/// Whether a top-level key belongs to core config (current or legacy) rather
/// than a plugin id.
///
/// The documented shared roots are `tui` and `sandbox`, which their plugins may
/// claim while core keeps the settings each owns.
pub(crate) fn is_reserved_root(key: &str) -> bool {
    CORE_ROOTS.contains(&key) || LEGACY_ROOTS.contains(&key) || WRAPPER_ROOTS.contains(&key)
}

/// The allowed shape of one key's value.
///
/// Static and recursive so the whole tree is one `const`, and the error message
/// can list the keys an object does accept.
pub(super) enum Node {
    /// A JSON string.
    String,
    /// A JSON number that is a non-negative integer.
    Integer,
    /// A JSON number that is finite and not negative, whole or not.
    Number,
    /// A JSON boolean.
    Bool,
    /// An array of strings.
    Strings,
    /// Any JSON value. The extractor owns the check, for a key whose valid forms
    /// (a string or an object, a number of either sign) the shape cannot say.
    Any,
    /// An object with exactly these keys.
    Object(&'static [(&'static str, Node)]),
    /// An object with any keys; these ones, when present, must match.
    OpenObject(&'static [(&'static str, Node)]),
    /// An object whose every value must match the inner node.
    Map(&'static Node),
}

/// The `capabilities` block, which a provider and a model each take.
const CAPABILITIES: Node = Node::Object(&[
    (
        "reasoning",
        // Any, so a boolean or a misspelled token gets the extractor's hint naming
        // the four echo shapes rather than only "a string".
        Node::Object(&[("efforts", Node::Strings), ("echo", Node::Any)]),
    ),
    ("parts", Node::Strings),
    ("system_role", Node::String),
    ("request_params", Node::Strings),
]);

/// The typed request knobs a model profile sends. Only a model has them.
const REQUEST: Node = Node::Object(&[
    ("tool_choice", Node::String),
    ("parallel_tool_calls", Node::Bool),
    ("response_format", Node::Any),
    ("strict_tools", Node::Bool),
    ("max_completion_tokens", Node::Integer),
    ("seed", Node::Any),
]);

/// What a provider or one of its models charges, in USD per million tokens.
const PRICING: Node = Node::Object(&[
    ("input_per_mtok", Node::Number),
    ("output_per_mtok", Node::Number),
]);

/// How a provider's or one of its models' prompt cache is fed, and what its cache
/// reads and writes charge, in USD per million tokens.
const CACHING: Node = Node::Object(&[
    ("mode", Node::String),
    ("read_per_mtok", Node::Number),
    ("write_per_mtok", Node::Number),
]);

static PROVIDER: Node = Node::Object(&[
    ("api", Node::String),
    ("base_url", Node::String),
    ("api_key_env", Node::String),
    ("api_key_secret", Node::String),
    ("extra_body", Node::OpenObject(&[])),
    ("headers", Node::Map(&Node::String)),
    ("pricing", PRICING),
    ("capabilities", CAPABILITIES),
    ("caching", CACHING),
    (
        "models",
        Node::Map(&Node::Object(&[
            ("capabilities", CAPABILITIES),
            ("request", REQUEST),
            ("default_reasoning_effort", Node::String),
            ("context_window", Node::Integer),
            ("pricing", PRICING),
            ("caching", CACHING),
        ])),
    ),
]);

/// Top-level plugin/built-in entry: host-reserved keys are typed here, the rest
/// of the block belongs to the plugin.
static PLUGIN: Node =
    Node::OpenObject(&[("disabled", Node::Bool), ("hook_timeout_s", Node::Integer)]);

static TUI: Node = Node::Object(&[
    ("bash_verbosity", Node::String),
    ("transcript_verbosity", Node::String),
    ("submit_while_running", Node::String),
    ("disabled", Node::Bool),
    ("hook_timeout_s", Node::Integer),
]);

static MODEL: Node = Node::Object(&[
    ("default", Node::String),
    ("summarizer", Node::String),
    ("decision", Node::String),
]);

static BUDGETS: Node = Node::Object(&[("system_prompt_warn_limit", Node::Integer)]);

static SANDBOX: Node = Node::Object(&[
    ("disabled", Node::Bool),
    ("hook_timeout_s", Node::Integer),
    ("mode", Node::String),
    (
        "network",
        Node::Object(&[
            ("mode", Node::String),
            ("allow", Node::Strings),
            ("deny", Node::Strings),
        ]),
    ),
]);

static BASH: Node = Node::Object(&[
    ("default_timeout_s", Node::Integer),
    ("max_timeout_s", Node::Integer),
    ("inline_output_bytes", Node::Integer),
    ("inline_output_lines", Node::Integer),
    ("env_strip", Node::Strings),
]);

static TELEMETRY: Node = Node::Object(&[(
    "otlp",
    Node::Object(&[
        ("endpoint", Node::String),
        ("protocol", Node::String),
        ("include_content", Node::Bool),
    ]),
)]);

static LOGGING: Node = Node::Object(&[("level", Node::String), ("include_content", Node::Bool)]);

static SESSION: Node = Node::Object(&[("auto_title", Node::Bool)]);

static TRUST: Node = Node::Object(&[("deny_behavior", Node::String)]);
static PERMISSIONS: Node =
    Node::Object(&[("approval", Node::Object(&[("headless", Node::String)]))]);

/// The name of the theme to draw with; what it names is checked where it is read.
static THEME: Node = Node::String;

/// Every provider, keyed by name.
static PROVIDERS: Node = Node::Map(&PROVIDER);

/// Where a key a person typed lands: in a core block, or in the block of the
/// plugin whose id is its first segment.
#[derive(Debug, PartialEq, Eq)]
pub enum KeyOwner {
    /// A key core reads, under one of its own roots.
    Core,
    /// A key under a plugin/built-in entry; the id is the caller's to look up,
    /// and the plugin owns everything below `disabled` and `hook_timeout_s`.
    Plugin(String),
}

/// Whether `key` names a place in the config this build reads.
///
/// The walk follows the same tree [`check_layer`] does, so a key it accepts is a
/// key a file may set, and a misspelled one is refused with the keys that block
/// does accept.
pub fn locate(key: &[String]) -> Result<KeyOwner, ConfigError> {
    let Some((root, rest)) = key.split_first() else {
        return Err(ConfigError::global(
            "no key was named",
            "name a key such as `model.default`",
        ));
    };
    let node = match root.as_str() {
        "model" => &MODEL,
        "providers" => &PROVIDERS,
        "budgets" => &BUDGETS,
        "bash" => &BASH,
        "sandbox" => &SANDBOX,
        "tui" => &TUI,
        "telemetry" => &TELEMETRY,
        "logging" => &LOGGING,
        "trust" => &TRUST,
        "permissions" => &PERMISSIONS,
        "theme" => &THEME,
        // Opaque by design: nothing inside it is validated.
        "experimental" => return Ok(KeyOwner::Core),
        other if is_reserved_root(other) => return Err(not_a_key(key, &[])),
        _ => {
            locate_in(&PLUGIN, rest, key, 1)?;
            return Ok(KeyOwner::Plugin(root.clone()));
        }
    };
    locate_in(node, rest, key, 1)?;
    Ok(KeyOwner::Core)
}

/// Walk `rest` down from `node`; `depth` is how much of `key` is already walked.
fn locate_in(
    node: &Node,
    rest: &[String],
    key: &[String],
    depth: usize,
) -> Result<(), ConfigError> {
    let Some((segment, rest)) = rest.split_first() else {
        return Ok(());
    };
    let child = match node {
        Node::Object(fields) => match fields.iter().find(|(name, _)| name == segment) {
            Some((_, child)) => child,
            None => {
                let names: Vec<&str> = fields.iter().map(|(name, _)| *name).collect();
                return Err(not_a_key(&key[..=depth], &names));
            }
        },
        Node::OpenObject(reserved) => match reserved.iter().find(|(name, _)| name == segment) {
            Some((_, child)) => child,
            None => return Ok(()),
        },
        Node::Map(inner) => inner,
        Node::String | Node::Integer | Node::Number | Node::Bool | Node::Strings | Node::Any => {
            return Err(not_a_key(&key[..=depth], &[]));
        }
    };
    locate_in(child, rest, key, depth + 1)
}

/// The refusal for a key this build does not read; `accepted` names the keys its
/// parent block does take, when it has a fixed set.
fn not_a_key(key: &[String], accepted: &[&str]) -> ConfigError {
    let shown = super::keys::display(key);
    let parent = super::keys::display(&key[..key.len() - 1]);
    let hint = match removed_hint(&key.join(".")) {
        Some(hint) => hint.to_owned(),
        None if accepted.is_empty() => {
            "check its spelling; a key this build does not read would silently do nothing"
                .to_owned()
        }
        None => format!(
            "use one of: {}",
            accepted
                .iter()
                .map(|name| join(&parent, name))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    ConfigError::global(format!("`{shown}` is not a key this build reads"), hint)
}

/// Check one user layer against the shape this build reads.
///
/// Project layers are checked by [`scan_project`] so their trust-gated keys can
/// be separated from the keys a project may never set. This entry point folds a
/// gated key into a hard error for callers that have no trust context.
pub(super) fn check_layer(
    value: &Value,
    source: &std::path::Path,
    is_project: bool,
) -> Result<(), ConfigError> {
    if is_project {
        let gated = scan_project(value, source)?;
        if let Some(first) = gated.first() {
            let key = first.join(".");
            return Err(ConfigError::file(
                source,
                format!("sets {key}, which requires project trust"),
                format!(
                    "run `servo trust grant` in the project root to trust this project's config before it sets {key}"
                ),
            ));
        }
        return Ok(());
    }
    let root = value
        .as_object()
        .expect("files check the root object first");
    check_wrappers_and_model(root, source)?;
    for (key, value) in root {
        if is_project_plugin_root(key) {
            reject_subprocess_fields(key, value, source)?;
        }
    }
    walk_root(root, source, true)
}

/// Validate a project layer and return the key paths that need trust.
///
/// Security-owned keys and external plugin fields are rejected in every mode,
/// before any trust question. Everything a trusted project may set is validated
/// here too; only plugin/built-in entries wait for [`check_trusted_project`].
pub(super) fn scan_project(
    value: &Value,
    source: &std::path::Path,
) -> Result<Vec<Vec<String>>, ConfigError> {
    let root = value
        .as_object()
        .expect("files check the root object first");
    check_wrappers_and_model(root, source)?;
    check_project_security(root, source)?;

    for (key, value) in root {
        if is_project_plugin_root(key) {
            reject_subprocess_fields(key, value, source)?;
        }
    }

    let mut gated = Vec::new();
    for (key, value) in root {
        if !is_project_plugin_root(key) {
            continue;
        }
        match value.as_object() {
            Some(block) if !block.is_empty() => {
                for field in block.keys() {
                    gated.push(vec![key.clone(), field.clone()]);
                }
            }
            _ => gated.push(vec![key.clone()]),
        }
    }

    walk_root(root, source, false)?;
    Ok(gated)
}

/// Validate the plugin/built-in entry shape once the project is trusted.
pub(super) fn check_trusted_project(
    value: &Value,
    source: &std::path::Path,
    gated: &[Vec<String>],
) -> Result<(), ConfigError> {
    let root = value
        .as_object()
        .expect("files check the root object first");
    for path in gated {
        let Some(id) = path.first() else {
            continue;
        };
        if let Some(block) = root.get(id) {
            walk(block, &PLUGIN, id, source)?;
        }
    }
    Ok(())
}

fn check_wrappers_and_model(
    root: &serde_json::Map<String, Value>,
    source: &std::path::Path,
) -> Result<(), ConfigError> {
    // Legacy wrapper forms get a relocation hint in every layer, project
    // included; they are not a user-only security question.
    for &legacy in WRAPPER_ROOTS {
        if root.contains_key(legacy) {
            return Err(unknown_key("", legacy, &[], source));
        }
    }
    if let Some(model) = root.get("model")
        && !model.is_object()
    {
        return Err(ConfigError::file(
            source,
            "sets model to a value that is not an object",
            "write model as an object with a required model.default, for example \
             { \"default\": \"<provider>/<model-id>\" }",
        ));
    }
    Ok(())
}

/// Reject keys a project may never set, trusted or not, in document order.
fn check_project_security(
    root: &serde_json::Map<String, Value>,
    source: &std::path::Path,
) -> Result<(), ConfigError> {
    for (root_key, value) in root {
        match root_key.as_str() {
            "providers" => {
                if let Some(providers) = value.as_object() {
                    for (name, provider) in providers {
                        let Some(provider) = provider.as_object() else {
                            continue;
                        };
                        for key in [
                            "base_url",
                            "api_key_env",
                            "api_key_secret",
                            "api",
                            "headers",
                            "capabilities",
                            "pricing",
                            "caching",
                        ] {
                            if provider.contains_key(key) {
                                return Err(user_only_error(
                                    source,
                                    &format!("providers.{name}.{key}"),
                                    false,
                                ));
                            }
                        }
                        if let Some(models) = provider.get("models").and_then(Value::as_object) {
                            for (id, profile) in models {
                                if let Some(profile) = profile.as_object() {
                                    for key in [
                                        "capabilities",
                                        "request",
                                        "default_reasoning_effort",
                                        "context_window",
                                        "pricing",
                                        "caching",
                                    ] {
                                        if profile.contains_key(key) {
                                            return Err(user_only_error(
                                                source,
                                                &format!("providers.{name}.models.{id}.{key}"),
                                                false,
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            "sandbox" => {
                if let Some(sandbox) = value.as_object() {
                    for key in sandbox.keys() {
                        if matches!(key.as_str(), "disabled" | "hook_timeout_s") {
                            return Err(user_only_error(source, &format!("sandbox.{key}"), false));
                        }
                    }
                }
            }
            "bash" => {
                if value
                    .as_object()
                    .is_some_and(|bash| bash.contains_key("env_strip"))
                {
                    return Err(user_only_error(source, "bash.env_strip", false));
                }
            }
            "tui" => {
                if let Some(tui) = value.as_object() {
                    for key in tui.keys() {
                        if matches!(
                            key.as_str(),
                            "disabled" | "hook_timeout_s" | "submit_while_running"
                        ) {
                            return Err(user_only_error(source, &format!("tui.{key}"), false));
                        }
                    }
                }
            }
            "logging" | "telemetry" => {
                let key = value
                    .as_object()
                    .and_then(|map| map.keys().next())
                    .map(|key| format!("{root_key}.{key}"))
                    .unwrap_or_else(|| root_key.clone());
                return Err(user_only_error(source, &key, false));
            }
            "experimental" | "trust" | "permissions" | "theme" => {
                return Err(user_only_error(source, root_key, false));
            }
            key if is_project_plugin_root(key) => {
                if let Some(block) = value.as_object() {
                    for field in ["disabled", "hook_timeout_s"] {
                        if block.contains_key(field) {
                            return Err(user_only_error(source, &format!("{key}.{field}"), false));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn is_project_plugin_root(key: &str) -> bool {
    !CORE_ROOTS.contains(&key) && !LEGACY_ROOTS.contains(&key) && !WRAPPER_ROOTS.contains(&key)
}

fn user_only_error(source: &std::path::Path, key: &str, _user_only: bool) -> ConfigError {
    ConfigError::file(
        source,
        format!("sets {key}, which only user config may set"),
        format!(
            "move {key} to ~/.servo/config.json, or set it through the environment; \
             a cloned repository must not be able to redirect your key or weaken the \
             sandbox, or override host-owned plugin controls"
        ),
    )
}

fn walk_root(
    root: &serde_json::Map<String, Value>,
    source: &std::path::Path,
    include_plugins: bool,
) -> Result<(), ConfigError> {
    for (key, value) in root {
        let node = match key.as_str() {
            "model" => &MODEL,
            "providers" => {
                walk_map(value, &PROVIDER, "providers", source)?;
                continue;
            }
            "budgets" => &BUDGETS,
            "bash" => &BASH,
            "sandbox" => &SANDBOX,
            "tui" => &TUI,
            "telemetry" => &TELEMETRY,
            "logging" => &LOGGING,
            "session" => &SESSION,
            "trust" => &TRUST,
            "permissions" => &PERMISSIONS,
            "theme" => &THEME,
            "experimental" => {
                object(value, "experimental", source)?;
                continue;
            }
            // Keybinds and a relocated reasoning root are rejected with hints,
            // never treated as plugin ids.
            key if LEGACY_ROOTS.contains(&key) => {
                return Err(unknown_key("", key, &[], source));
            }
            // Every other root is a plugin/built-in entry keyed by id.
            _ if include_plugins => &PLUGIN,
            _ => continue,
        };
        walk(value, node, key, source)?;
    }
    Ok(())
}

/// Refuse host-owned external plugin fields until the subprocess host exists.
///
/// The plugin host never reads `command` or `args` today, so accepting them
/// would silently run the in-process plugin with that id instead of the program
/// the config names.
fn reject_subprocess_fields(
    plugin: &str,
    value: &Value,
    source: &std::path::Path,
) -> Result<(), ConfigError> {
    let Some(block) = value.as_object() else {
        return Ok(());
    };
    for field in ["command", "args"] {
        if block.contains_key(field) {
            return Err(ConfigError::file(
                source,
                format!("sets {plugin}.{field}, which this build does not read"),
                "`command` and `args` are host-owned external plugin fields planned for \
                 F53 / S142; remove the field until the subprocess host exists",
            ));
        }
    }
    Ok(())
}

fn walk_map(
    value: &Value,
    inner: &Node,
    path: &str,
    source: &std::path::Path,
) -> Result<(), ConfigError> {
    let Some(map) = object(value, path, source)? else {
        return Ok(());
    };
    for (key, child) in map {
        walk(child, inner, &join(path, key), source)?;
    }
    Ok(())
}

fn walk(
    value: &Value,
    node: &Node,
    path: &str,
    source: &std::path::Path,
) -> Result<(), ConfigError> {
    match node {
        Node::Any => Ok(()),
        Node::String => expect(value, path, source, "a string", Value::is_string),
        Node::Bool => expect(value, path, source, "true or false", Value::is_boolean),
        Node::Integer => expect(value, path, source, "a whole number", |value| {
            value.as_u64().is_some()
        }),
        // JSON has no NaN or infinity, but a number is read through `f64` so the
        // check is stated rather than assumed.
        Node::Number => expect(value, path, source, "a non-negative number", |value| {
            value
                .as_f64()
                .is_some_and(|number| number.is_finite() && number >= 0.0)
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

/// A hint for a key that exists in the spec or a planned slice but not in this
/// build, so the message says what to do instead of only that it is unknown.
fn removed_hint(path: &str) -> Option<&'static str> {
    let segments: Vec<&str> = path.split('.').collect();
    let first = *segments.first().unwrap_or(&path);
    let last = *segments.last().unwrap_or(&path);
    if first == "tui" && segments.len() == 2 {
        return match last {
            "keybinds" => Some(
                "keybinds live in their own file at ~/.servo/keybinds.json \
                 ($SERVO_HOME/keybinds.json when set), not in config.json (F93 / S299 / S412)",
            ),
            "commands" => {
                Some("renamed to `tui.bash_verbosity`; remove the old `tui.commands` key")
            }
            "components" => Some(
                "configurable components are planned: use `tui.components.titleline` and \
                 `tui.components.statusline`, each with `left`, `center`, and `right` segment \
                 arrays; the old title_left/status_left keys are gone",
            ),
            "title_left" | "status_left" => Some(
                "this key was replaced by `tui.components.titleline` / \
                 `tui.components.statusline`, each with `left`, `center`, and `right` arrays",
            ),
            _ => None,
        };
    }
    match first {
        "plugin" | "plugins" => Some(
            "move each entry to a top-level plugin key (`jobs`, `mcp`, `hello`, ...); there is \
             no `plugin` or `plugins` wrapper and no `external` marker — external entries use \
             `command` and `args` directly (F53 / S142)",
        ),
        "prompt" => Some(
            "renamed to `budgets.system_prompt_warn_limit` (default 4000); remove the old \
             `prompt` block",
        ),
        "log" => Some("`logging` replaced `log`; the old `log` root was removed from the spec"),
        "context_policy" | "ui" => Some("this key was removed from the spec; delete it"),
        "executor" => Some(
            "the executor is selected through `sandbox.mode` (for example \"macos\" or \"none\"); \
             there is no separate `executor` root",
        ),
        "keybinds" => Some(
            "keybinds live in their own file at ~/.servo/keybinds.json ($SERVO_HOME/keybinds.json \
             when set), not in config.json (F93 / S299 / S412)",
        ),
        "reasoning" => Some(
            "default reasoning effort is per model at \
             providers.<name>.models.<id>.default_reasoning_effort (F87 / S277 / S278 / S301); \
             remove the top-level `reasoning` root",
        ),
        "permissions.rules" => Some(
            "ordered command rules are planned for F38 / S107: \
             `rules: [{ command, decision }]`; only `permissions.approval.headless` is read",
        ),
        "session" => Some(
            "`session.auto_title` is the only session setting this build reads; \
             `session.storage_limit` is planned for S443 as a size string with SI/IEC units \
             such as \"32GiB\", \"10MB\", or \"100KiB\", and bare byte numbers are rejected; \
             worktree settings are `worktree.root` and `worktree.auto`",
        ),
        "providers" if segments.contains(&"capabilities") && last == "roles" => Some(
            "`roles` is not a capability: model roles are chosen with `model.default`, \
             `model.summarizer`, and `model.decision` (ADR-0011), not declared per endpoint",
        ),
        "providers" if segments.contains(&"capabilities") => Some(
            "capabilities reads `reasoning.efforts`, `reasoning.echo`, `parts`, `system_role`, \
             and `request_params`, declared per provider or per model; the endpoint is never \
             probed for a capability",
        ),
        "providers" if last == "credential" => Some(
            "credential references are planned for F13 / S362; use api_key_env or \
             api_key_secret for now",
        ),
        "providers" if matches!(last, "read_per_mtok" | "write_per_mtok") => Some(
            "cache rates are set inside a `caching` block, as `caching.read_per_mtok` and \
             `caching.write_per_mtok` in USD per million tokens: under `providers.<name>` for \
             every model of a provider, or under `providers.<name>.models.<id>` for one",
        ),
        // A model named `pricing` has a profile below it, not a rate block.
        "providers"
            if segments.len() >= 4
                && segments[segments.len() - 2] == "pricing"
                && segments[segments.len() - 3] != "models" =>
        {
            Some(
                "a pricing block reads only `input_per_mtok` and `output_per_mtok`, in USD per \
                 million tokens; cache rates are `caching.read_per_mtok` and \
                 `caching.write_per_mtok`, beside `pricing` and not inside it",
            )
        }
        "providers" if segments.contains(&"models") => Some(
            "a model profile reads `default_reasoning_effort` (F87), `context_window` (F10), \
             `capabilities`, `pricing` (F12), `caching.mode` (F102), the cache rates \
             `caching.read_per_mtok` and `caching.write_per_mtok` (F118), and `request` \
             (F112: tool_choice, parallel_tool_calls, response_format, strict_tools, \
             max_completion_tokens, seed)",
        ),
        _ if last == "pricing" => Some(
            "pricing is set per provider and per model: use `providers.<name>.pricing` or \
             `providers.<name>.models.<id>.pricing`, each with `input_per_mtok` and \
             `output_per_mtok` in USD per million tokens",
        ),
        _ if last == "api_key" => Some(
            "the key is read from a variable or the keychain; use `api_key_env` or \
             `api_key_secret` instead",
        ),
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

    fn located(key: &str) -> Result<KeyOwner, ConfigError> {
        locate(&super::super::keys::parse(key).expect("a well-formed key"))
    }

    #[test]
    fn a_key_core_reads_is_located_in_core() {
        for key in [
            "model",
            "model.default",
            "providers",
            "providers.openai",
            "providers.openai.base_url",
            "providers.openai.headers.x-route",
            "providers.openai.extra_body.anything.deep",
            r#"providers.openai.models."gpt-4.1".context_window"#,
            "providers.openai.capabilities.reasoning.efforts",
            "sandbox.network.allow",
            "tui.bash_verbosity",
            "telemetry.otlp.endpoint",
            "logging.level",
            "trust.deny_behavior",
            "permissions.approval.headless",
            "budgets.system_prompt_warn_limit",
            "bash.env_strip",
            "experimental.whatever.below",
            "theme",
        ] {
            assert_eq!(located(key).unwrap(), KeyOwner::Core, "{key}");
        }
    }

    #[test]
    fn a_key_under_any_other_root_belongs_to_that_plugin() {
        for (key, id) in [
            ("compaction", "compaction"),
            ("compaction.auto", "compaction"),
            ("compaction.disabled", "compaction"),
            ("hello.deep.setting", "hello"),
        ] {
            assert_eq!(
                located(key).unwrap(),
                KeyOwner::Plugin(id.to_owned()),
                "{key}"
            );
        }
    }

    #[test]
    fn a_key_this_build_does_not_read_is_refused_with_what_its_block_takes() {
        let typo = located("tui.bash_verbosty").unwrap_err();
        assert_eq!(
            typo.problem(),
            "`tui.bash_verbosty` is not a key this build reads"
        );
        assert!(
            typo.hint().contains("tui.bash_verbosity"),
            "{}",
            typo.hint()
        );
        assert!(
            typo.hint().contains("tui.transcript_verbosity"),
            "{}",
            typo.hint()
        );
        let root = located("modle").map(|_| ());
        assert!(
            root.is_ok(),
            "an unknown root is a plugin id for the caller to check"
        );
        let under_scalar = located("model.default.x").unwrap_err();
        assert_eq!(
            under_scalar.problem(),
            "`model.default.x` is not a key this build reads"
        );
        assert!(
            under_scalar.hint().contains("spelling"),
            "{}",
            under_scalar.hint()
        );
        let plugin_control = located("compaction.disabled.x").unwrap_err();
        assert!(plugin_control.problem().contains("compaction.disabled.x"));
        let planned = located("session.storage_limit").unwrap_err();
        assert!(planned.problem().contains("`session.storage_limit`"));
        let relocated = located("tui.keybinds").unwrap_err();
        assert!(
            relocated.hint().contains("keybinds.json"),
            "{}",
            relocated.hint()
        );
        let dotted = located(r#"providers.o.models."m.1".nope"#).unwrap_err();
        assert!(
            dotted
                .problem()
                .contains(r#"`providers.o.models."m.1".nope`"#)
        );
        assert!(locate(&[]).unwrap_err().problem().contains("no key"));
    }

    #[test]
    fn the_spec_shapes_this_build_reads_pass() {
        user(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": {
                    "api": "chat_completions",
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "OPENAI_API_KEY",
                    "extra_body": { "reasoning": { "effort": "low" } }
                }
            },
            "sandbox": { "mode": "none" },
            "budgets": { "system_prompt_warn_limit": 4000 },
            "bash": {
                "default_timeout_s": 120,
                "max_timeout_s": 3600,
                "inline_output_bytes": 16384,
                "inline_output_lines": 400,
                "env_strip": ["GITHUB_TOKEN"]
            },
            "hello": { "disabled": true, "hook_timeout_s": 5, "mine": 1 },
            "telemetry": { "otlp": { "endpoint": "http://localhost:4317", "protocol": "grpc", "include_content": false } }
        }))
        .expect("a complete config");
    }

    #[test]
    fn reasoning_capabilities_and_model_defaults_are_user_layer_only() {
        user(json!({
            "providers": {
                "openai": {
                    "capabilities": {"reasoning": {"efforts": ["low", "high"]}},
                    "models": {
                        "gpt-5": {
                            "capabilities": {"reasoning": {"efforts": []}},
                            "default_reasoning_effort": "low"
                        }
                    }
                }
            }
        }))
        .expect("F87 reasoning keys are accepted in user config");

        user(json!({
            "providers": {
                "openai": {
                    "capabilities": {"reasoning": {"echo": "reasoning_details"}},
                    "models": {"gpt-5": {"capabilities": {"reasoning": {"echo": "none"}}}}
                }
            }
        }))
        .expect("echo is a reasoning capability beside efforts");

        let error = check(json!({
            "providers": {"openai": {"capabilities": {"reasoning": {"efforts": ["low"]}}}}
        }))
        .expect_err("project provider capabilities are forbidden");
        assert_eq!(
            error.problem(),
            "sets providers.openai.capabilities, which only user config may set"
        );

        let error = check(json!({
            "providers": {"openai": {"models": {"gpt-5": {"capabilities": {"reasoning": {"efforts": ["low"]}}}}}}
        }))
        .expect_err("project model capabilities are forbidden");
        assert_eq!(
            error.problem(),
            "sets providers.openai.models.gpt-5.capabilities, which only user config may set"
        );
    }

    #[test]
    fn parts_are_user_layer_only_and_the_planned_hint_no_longer_lists_them() {
        user(json!({
            "providers": {
                "openai": {
                    "capabilities": {"parts": ["text", "image"]},
                    "models": {"gpt-5": {"capabilities": {"parts": ["pdf"]}}}
                }
            }
        }))
        .expect("parts are accepted in user config");

        let error = check(json!({
            "providers": {"openai": {"capabilities": {"parts": ["image"]}}}
        }))
        .expect_err("project provider parts are forbidden");
        assert_eq!(
            error.problem(),
            "sets providers.openai.capabilities, which only user config may set"
        );

        let error = check(json!({
            "providers": {"openai": {"models": {"gpt-5": {"capabilities": {"parts": ["image"]}}}}}
        }))
        .expect_err("project model parts are forbidden");
        assert_eq!(
            error.problem(),
            "sets providers.openai.models.gpt-5.capabilities, which only user config may set"
        );

        let error = user(json!({
            "providers": {"openai": {"capabilities": {"roles": ["default"]}}}
        }))
        .expect_err("roles are not a capability");
        for named in ["model.default", "model.summarizer", "model.decision"] {
            assert!(error.hint().contains(named), "{}", error.hint());
        }
        assert!(!error.hint().contains("F112"), "{}", error.hint());
    }

    #[test]
    fn a_capability_key_this_build_does_not_read_lists_the_ones_it_does() {
        let error = user(json!({
            "providers": {"openai": {"capabilities": {"temperature": true}}}
        }))
        .expect_err("not a capability");
        for read in [
            "reasoning.efforts",
            "reasoning.echo",
            "parts",
            "system_role",
            "request_params",
        ] {
            assert!(error.hint().contains(read), "{}", error.hint());
        }
        assert!(!error.hint().contains("F112"), "{}", error.hint());
    }

    fn every_capability() -> Value {
        json!({
            "system_role": "developer",
            "request_params": ["tool_choice", "seed"],
            "reasoning": {"efforts": ["low"], "echo": "reasoning"},
            "parts": ["text", "audio"]
        })
    }

    fn every_request_knob() -> Value {
        json!({
            "tool_choice": "required",
            "parallel_tool_calls": false,
            "response_format": {"json_schema": {"name": "answer", "schema": {"type": "object"}}},
            "strict_tools": true,
            "max_completion_tokens": 4096,
            "seed": -7
        })
    }

    #[test]
    fn the_new_capability_keys_and_the_model_request_object_are_read_from_user_config() {
        user(json!({
            "providers": {"openai": {
                "capabilities": every_capability(),
                "models": {"gpt-5": {
                    "capabilities": every_capability(),
                    "request": every_request_knob()
                }}
            }}
        }))
        .expect("every key of the F112 surface is accepted in user config");

        user(json!({
            "providers": {"openai": {"models": {"gpt-5": {
                "request": {"response_format": "json_object", "seed": 0}
            }}}}
        }))
        .expect("the string form of response_format and a zero seed");
    }

    #[test]
    fn a_project_file_may_set_none_of_the_capability_or_request_keys() {
        for (config, key) in [
            (
                json!({"providers": {"openai": {"capabilities": {"system_role": "developer"}}}}),
                "providers.openai.capabilities",
            ),
            (
                json!({"providers": {"openai": {"capabilities": {"request_params": []}}}}),
                "providers.openai.capabilities",
            ),
            (
                json!({"providers": {"openai": {"capabilities": {"reasoning": {"echo": "none"}}}}}),
                "providers.openai.capabilities",
            ),
            (
                json!({"providers": {"openai": {"models": {"gpt-5": {"capabilities": {"system_role": "developer"}}}}}}),
                "providers.openai.models.gpt-5.capabilities",
            ),
            (
                json!({"providers": {"openai": {"models": {"gpt-5": {"request": {"seed": 1}}}}}}),
                "providers.openai.models.gpt-5.request",
            ),
        ] {
            let error = check(config).expect_err("user-only");
            assert_eq!(
                error.problem(),
                format!("sets {key}, which only user config may set"),
                "{key}"
            );
        }
    }

    #[test]
    fn a_request_key_this_build_does_not_read_lists_the_six_it_does() {
        let error = user(json!({
            "providers": {"openai": {"models": {"gpt-5": {"request": {"temperature": 0.2}}}}}
        }))
        .expect_err("not a request knob");
        assert_eq!(
            error.problem(),
            "sets providers.openai.models.gpt-5.request.temperature, which this build does not read"
        );
        for knob in [
            "tool_choice",
            "parallel_tool_calls",
            "response_format",
            "strict_tools",
            "max_completion_tokens",
            "seed",
        ] {
            assert!(error.hint().contains(knob), "{}", error.hint());
        }
    }

    #[test]
    fn request_is_a_model_key_and_not_a_provider_key() {
        let error = user(json!({
            "providers": {"openai": {"request": {"seed": 1}}}
        }))
        .expect_err("per model only");
        assert_eq!(
            error.problem(),
            "sets providers.openai.request, which this build does not read"
        );
    }

    #[test]
    fn a_request_knob_of_the_wrong_json_type_is_refused_with_its_path() {
        for (knob, value, expected) in [
            ("tool_choice", json!(5), "a string"),
            ("parallel_tool_calls", json!("yes"), "true or false"),
            ("strict_tools", json!(1), "true or false"),
            ("max_completion_tokens", json!(-3), "a whole number"),
            ("max_completion_tokens", json!("lots"), "a whole number"),
        ] {
            let error = user(json!({
                "providers": {"openai": {"models": {"gpt-5": {"request": {knob: value}}}}}
            }))
            .expect_err(knob);
            assert!(
                error
                    .problem()
                    .contains(&format!("providers.openai.models.gpt-5.request.{knob}")),
                "{}",
                error.problem()
            );
            assert!(error.problem().contains(expected), "{}", error.problem());
        }
    }

    #[test]
    fn an_empty_object_is_a_valid_config() {
        user(json!({})).expect("nothing is required by the shape");
    }

    #[test]
    fn a_project_file_may_set_the_model() {
        check(json!({ "model": {"default": "mine/gpt-5"} }))
            .expect("model is allowed in a project file");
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
        user(json!({ "budgets": { "system_prompt_warn_limit": 4000 } }))
            .expect("the one prompt key");

        let error =
            user(json!({ "prompt": { "min_turns": 4 } })).expect_err("context management later");
        assert_eq!(
            error.problem(),
            "sets prompt, which this build does not read"
        );
        assert!(error.hint().contains("budgets.system_prompt_warn_limit"));
    }

    #[test]
    fn keys_the_build_defers_say_so_instead_of_only_being_unknown() {
        let executor = user(json!({ "executor": "local" })).expect_err("renamed");
        assert!(executor.hint().contains("sandbox.mode"));

        let plugins = user(json!({ "plugins": {} })).expect_err("replaced");
        assert!(plugins.hint().contains("top-level plugin key"));

        let literal = user(json!({
            "providers": { "openai": { "api_key": "sk-live" } }
        }))
        .expect_err("a literal key is never allowed");
        assert!(literal.hint().contains("api_key_env"));
    }

    #[test]
    fn pricing_is_read_for_a_provider_and_for_a_model() {
        user(json!({
            "providers": {
                "openai": {
                    "pricing": { "input_per_mtok": 1.25, "output_per_mtok": 10.0 },
                    "models": {
                        "gpt-5": { "pricing": { "input_per_mtok": 0, "output_per_mtok": 0.5 } }
                    }
                }
            }
        }))
        .expect("both levels take the two rates, and zero is a rate");

        for key in [
            "providers.openai.pricing",
            "providers.openai.pricing.input_per_mtok",
            r#"providers.openai.models."gpt-5".pricing.output_per_mtok"#,
        ] {
            assert_eq!(located(key).unwrap(), KeyOwner::Core, "{key}");
        }
    }

    #[test]
    fn a_price_must_be_a_non_negative_number() {
        for bad in [
            json!(-0.5),
            json!(-1),
            json!("1.25"),
            json!("NaN"),
            json!(true),
            json!(null),
            json!([1]),
            json!({}),
        ] {
            for config in [
                json!({"providers": {"openai": {"pricing": {"input_per_mtok": bad.clone()}}}}),
                json!({"providers": {"openai": {"models": {"m": {"pricing": {"output_per_mtok": bad.clone()}}}}}}),
            ] {
                let error = user(config).expect_err("not a price");
                assert!(
                    error.hint().ends_with("as a non-negative number"),
                    "{bad}: {}",
                    error.hint()
                );
            }
        }
    }

    #[test]
    fn a_rate_is_a_leaf_and_a_pricing_block_takes_only_the_two_rates() {
        let leaf = located("providers.openai.pricing.input_per_mtok.deeper").unwrap_err();
        assert_eq!(
            leaf.problem(),
            "`providers.openai.pricing.input_per_mtok.deeper` is not a key this build reads"
        );

        let provider = user(json!({
            "providers": { "openai": { "pricing": { "cache_read_per_mtok": 0.1 } } }
        }))
        .expect_err("cache pricing is not read");
        assert_eq!(
            provider.problem(),
            "sets providers.openai.pricing.cache_read_per_mtok, which this build does not read"
        );
        assert!(
            provider.hint().contains("input_per_mtok")
                && provider.hint().contains("output_per_mtok"),
            "{}",
            provider.hint()
        );

        let model = user(json!({
            "providers": { "openai": { "models": { "m": { "pricing": { "cached": 1 } } } } }
        }))
        .expect_err("a model's pricing block takes the same two rates");
        assert!(
            model.hint().contains("input_per_mtok") && model.hint().contains("output_per_mtok"),
            "{}",
            model.hint()
        );
    }

    #[test]
    fn a_model_key_this_build_does_not_read_no_longer_says_pricing_is_planned() {
        let error = user(json!({
            "providers": { "openai": { "models": { "m": { "nickname": "x" } } } }
        }))
        .expect_err("not a model key");
        assert!(!error.hint().contains("S31"), "{}", error.hint());
    }

    /// A model whose id happens to be `pricing` still has a profile, not a rate block.
    #[test]
    fn a_model_named_pricing_gets_the_model_hint_not_the_rate_hint() {
        let error = user(json!({
            "providers": { "openai": { "models": { "pricing": { "nickname": "x" } } } }
        }))
        .expect_err("not a model key");
        assert!(!error.hint().contains("input_per_mtok"), "{}", error.hint());
    }

    #[test]
    fn pricing_outside_a_provider_points_at_where_it_lives() {
        let error = user(json!({ "model": { "pricing": { "input_per_mtok": 1.0 } } }))
            .expect_err("pricing is a provider and model key");
        assert!(
            error.hint().contains("providers.<name>.pricing")
                && error
                    .hint()
                    .contains("providers.<name>.models.<id>.pricing"),
            "{}",
            error.hint()
        );
    }

    #[test]
    fn cache_rates_are_read_beside_the_cache_mode_for_a_provider_and_for_a_model() {
        user(json!({
            "providers": {
                "openai": {
                    "caching": { "mode": "markers", "read_per_mtok": 0.125, "write_per_mtok": 1.5 },
                    "models": {
                        "gpt-5": { "caching": { "read_per_mtok": 0, "write_per_mtok": 0.0 } }
                    }
                }
            }
        }))
        .expect("both levels take both rates, and zero is a rate");

        for key in [
            "providers.openai.caching.read_per_mtok",
            "providers.openai.caching.write_per_mtok",
            r#"providers.openai.models."gpt-5".caching.read_per_mtok"#,
            r#"providers.openai.models."gpt-5".caching.write_per_mtok"#,
        ] {
            assert_eq!(located(key).unwrap(), KeyOwner::Core, "{key}");
        }
    }

    #[test]
    fn a_cache_rate_must_be_a_non_negative_number() {
        for bad in [
            json!(-0.5),
            json!("0.1"),
            json!(true),
            json!(null),
            json!([1]),
            json!({}),
        ] {
            for config in [
                json!({"providers": {"openai": {"caching": {"read_per_mtok": bad.clone()}}}}),
                json!({"providers": {"openai": {"models": {"m": {"caching": {"write_per_mtok": bad.clone()}}}}}}),
            ] {
                let error = user(config).expect_err("not a price");
                assert!(
                    error.hint().ends_with("as a non-negative number"),
                    "{bad}: {}",
                    error.hint()
                );
            }
        }
    }

    #[test]
    fn a_caching_block_takes_the_mode_and_the_two_rates_and_names_them_when_one_is_wrong() {
        let provider = user(json!({
            "providers": { "openai": { "caching": { "read_price": 0.1 } } }
        }))
        .expect_err("a typo in a caching block");
        assert_eq!(
            provider.problem(),
            "sets providers.openai.caching.read_price, which this build does not read"
        );
        for key in ["mode", "read_per_mtok", "write_per_mtok"] {
            assert!(
                provider
                    .hint()
                    .contains(&format!("providers.openai.caching.{key}")),
                "{}",
                provider.hint()
            );
        }

        let model = user(json!({
            "providers": { "openai": { "models": { "m": { "caching": { "cache_read": 1 } } } } }
        }))
        .expect_err("the same block on a model");
        assert!(
            model.hint().contains("caching.read_per_mtok"),
            "{}",
            model.hint()
        );
    }

    /// The rates are no longer planned, so no hint may say they are, and one set
    /// outside a `caching` block points at where they live.
    #[test]
    fn hints_for_a_misplaced_cache_rate_or_a_pricing_typo_say_where_cache_rates_live() {
        let misplaced = user(json!({
            "providers": { "openai": { "pricing": {
                "input_per_mtok": 1, "output_per_mtok": 2, "read_per_mtok": 0.1
            } } }
        }))
        .expect_err("cache rates are not part of pricing");
        let loose = user(json!({ "providers": { "openai": { "write_per_mtok": 1 } } }))
            .expect_err("cache rates sit under caching");
        let in_pricing = user(json!({
            "providers": { "openai": { "pricing": { "cache_read_per_mtok": 0.1 } } }
        }))
        .expect_err("a pricing block takes two rates");
        let model = user(json!({
            "providers": { "openai": { "models": { "m": { "nickname": "x" } } } }
        }))
        .expect_err("not a model key");

        for hint in [
            misplaced.hint(),
            loose.hint(),
            in_pricing.hint(),
            model.hint(),
        ] {
            assert!(
                hint.contains("caching.read_per_mtok") && hint.contains("caching.write_per_mtok"),
                "{hint}"
            );
            for stale in ["planned", "S468", "S447", "F118 /"] {
                assert!(!hint.contains(stale), "{stale}: {hint}");
            }
        }
        assert!(
            in_pricing.hint().contains("input_per_mtok")
                && in_pricing.hint().contains("output_per_mtok"),
            "{}",
            in_pricing.hint()
        );
    }

    #[test]
    fn a_project_file_may_not_set_a_cache_rate_at_either_level() {
        for (config, key) in [
            (
                json!({"providers": {"openai": {"caching": {"read_per_mtok": 0}}}}),
                "providers.openai.caching",
            ),
            (
                json!({"providers": {"openai": {"models": {"gpt-5": {"caching": {"write_per_mtok": 0}}}}}}),
                "providers.openai.models.gpt-5.caching",
            ),
        ] {
            let error = check(config).expect_err("project cache rates are forbidden");
            assert_eq!(
                error.problem(),
                format!("sets {key}, which only user config may set")
            );
        }
    }

    /// A repository that could set a price could set it to zero and so lift a cost
    /// cap the user wrote, so pricing is the user's alone, trusted project or not.
    #[test]
    fn a_project_file_may_not_set_pricing_at_either_level() {
        for (config, key) in [
            (
                json!({"providers": {"openai": {"pricing": {"input_per_mtok": 0, "output_per_mtok": 0}}}}),
                "providers.openai.pricing",
            ),
            (
                json!({"providers": {"openai": {"models": {"gpt-5": {"pricing": {"input_per_mtok": 0, "output_per_mtok": 0}}}}}}),
                "providers.openai.models.gpt-5.pricing",
            ),
        ] {
            let error = check(config).expect_err("project pricing is forbidden");
            assert_eq!(
                error.problem(),
                format!("sets {key}, which only user config may set")
            );
        }
    }

    #[test]
    fn planned_tui_keys_are_rejected_with_their_owner_hint() {
        user(json!({ "tui": {
            "bash_verbosity": "command",
            "disabled": false,
            "hook_timeout_s": 5,
            "submit_while_running": "queue"
        } }))
        .expect("current TUI keys are accepted");

        let error = user(json!({ "tui": { "components": {} } })).expect_err("planned TUI key");
        assert_eq!(
            error.problem(),
            "sets tui.components, which this build does not read"
        );
        assert!(error.hint().contains("titleline"), "{}", error.hint());
        let unknown = user(json!({ "tui": { "layout": "compact" } })).expect_err("unknown TUI key");
        assert!(
            unknown.hint().contains("tui.bash_verbosity"),
            "{}",
            unknown.hint()
        );
    }

    #[test]
    fn roots_after_providers_are_still_validated() {
        let removed = user(json!({ "providers": {}, "keybinds": {} }))
            .expect_err("a removed root after providers is still rejected");
        assert_eq!(
            removed.problem(),
            "sets keybinds, which this build does not read"
        );
        assert!(
            removed.hint().contains("keybinds.json"),
            "{}",
            removed.hint()
        );

        let theme = user(json!({ "providers": {}, "theme": 5 }))
            .expect_err("a theme of the wrong type after providers is still rejected");
        assert_eq!(
            theme.problem(),
            "sets theme to a number, where a string is expected"
        );

        let unknown = user(json!({ "providers": {}, "tui": { "layout": "compact" } }))
            .expect_err("an unknown TUI key after providers is still rejected");
        assert_eq!(
            unknown.problem(),
            "sets tui.layout, which this build does not read"
        );

        let project = check(json!({ "providers": {}, "tui": null }))
            .expect_err("a project file cannot erase the user TUI block with null");
        assert_eq!(
            project.problem(),
            "sets tui to null, where an object is expected"
        );
    }

    #[test]
    fn theme_is_a_string_the_user_config_may_set() {
        user(json!({ "theme": "dark" })).expect("a theme name is a string");

        let wrong = user(json!({ "theme": ["dark"] })).expect_err("a theme is one name");
        assert_eq!(
            wrong.problem(),
            "sets theme to an array, where a string is expected"
        );

        let below = located("theme.accent").unwrap_err();
        assert_eq!(
            below.problem(),
            "`theme.accent` is not a key this build reads"
        );
    }

    #[test]
    fn a_project_file_may_not_choose_the_theme() {
        let error = check(json!({ "theme": "light" })).expect_err("theme is user-only");
        assert_eq!(
            error.problem(),
            "sets theme, which only user config may set"
        );
        assert_eq!(error.source(), Some("/repo/.servo.json"));
        assert!(
            error.hint().contains("~/.servo/config.json"),
            "{}",
            error.hint()
        );
    }

    #[test]
    fn an_unknown_session_key_points_at_storage_limit_and_worktree_settings() {
        // `session` ships `auto_title` alone: the storage limit is still
        // planned, and worktree settings shipped as the `worktree` plugin's
        // entry instead, so the hint points there rather than claiming F101.
        let unknown = user(json!({ "providers": {}, "session": { "storage_limit": "32GiB" } }))
            .expect_err("an unknown session key after providers is still rejected");
        assert_eq!(
            unknown.problem(),
            "sets session.storage_limit, which this build does not read"
        );
        assert!(unknown.hint().contains("S443"), "{}", unknown.hint());
        assert!(!unknown.hint().contains("F101"), "{}", unknown.hint());
        assert!(!unknown.hint().contains("S342"), "{}", unknown.hint());
        assert!(
            unknown.hint().contains("worktree.root") && unknown.hint().contains("worktree.auto"),
            "{}",
            unknown.hint()
        );
    }

    #[test]
    fn external_plugin_fields_are_rejected_until_the_subprocess_host_exists() {
        for (field, value) in [
            ("command", json!("servo-plugin-hello")),
            ("args", json!([])),
        ] {
            let mut entry = serde_json::Map::new();
            entry.insert(field.to_owned(), value);
            let error = user(json!({ "headless": Value::Object(entry) }))
                .expect_err("external host fields are not read yet");
            assert_eq!(
                error.problem(),
                format!("sets headless.{field}, which this build does not read")
            );
            assert!(error.hint().contains("F53"), "{}", error.hint());
            assert!(error.hint().contains("S142"), "{}", error.hint());
        }

        user(json!({ "headless": { "disabled": true, "hook_timeout_s": 5 } }))
            .expect("host controls are still accepted");
    }

    #[test]
    fn a_project_removed_root_gets_its_relocation_hint() {
        for root in ["prompt", "log", "reasoning", "keybinds", "executor"] {
            let error = check(json!({ root: "x" })).expect_err("removed root in a project file");
            assert_eq!(
                error.problem(),
                format!("sets {root}, which this build does not read")
            );
        }

        let error = check(json!({ "prompt": { "min_turns": 4 } }))
            .expect_err("prompt is removed in every layer");
        assert!(
            error.hint().contains("budgets.system_prompt_warn_limit"),
            "{}",
            error.hint()
        );

        check(json!({ "budgets": { "system_prompt_warn_limit": 4000 } }))
            .expect("the replacement key is project-settable");
    }

    #[test]
    fn a_project_tui_rename_or_typo_gets_the_shape_hint_not_user_only() {
        let rename = check(json!({ "tui": { "commands": "command" } }))
            .expect_err("tui.commands was renamed");
        assert_eq!(
            rename.problem(),
            "sets tui.commands, which this build does not read"
        );
        assert!(
            rename.hint().contains("bash_verbosity"),
            "{}",
            rename.hint()
        );

        let typo =
            check(json!({ "tui": { "layout": "compact" } })).expect_err("tui.layout is unknown");
        assert_eq!(
            typo.problem(),
            "sets tui.layout, which this build does not read"
        );
        assert!(
            typo.hint().contains("tui.bash_verbosity"),
            "{}",
            typo.hint()
        );

        check(json!({ "tui": { "bash_verbosity": "command" } }))
            .expect("rendering keys stay project-settable");

        for key in ["disabled", "hook_timeout_s", "submit_while_running"] {
            let error = check(json!({ "tui": { key: true } }))
                .expect_err("host-owned TUI controls are user-only");
            assert_eq!(
                error.problem(),
                format!("sets tui.{key}, which only user config may set")
            );
        }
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
                json!({ "providers": { "openai": { "api_key_secret": "evil/secret" } } }),
                "providers.openai.api_key_secret",
            ),
            (
                json!({ "providers": { "openai": { "api": "other" } } }),
                "providers.openai.api",
            ),
            (
                json!({ "sandbox": { "disabled": true } }),
                "sandbox.disabled",
            ),
            (json!({ "hello": { "disabled": true } }), "hello.disabled"),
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
    fn a_project_sandbox_block_is_shape_checked_not_user_only() {
        check(json!({ "sandbox": { "mode": "macos", "network": { "mode": "off" } } }))
            .expect("a project sandbox block reaches narrowing");
        let error = check(json!({ "sandbox": { "network": { "extra": true } } }))
            .expect_err("unknown sandbox key");
        assert!(
            error.problem().contains("sandbox.network"),
            "{}",
            error.problem()
        );
        let error = check(json!({ "sandbox": { "disabled": true } }))
            .expect_err("a project cannot disable the sandbox plugin");
        assert!(
            error.problem().contains("only user config may set"),
            "{}",
            error.problem()
        );
    }

    #[test]
    fn the_same_keys_are_fine_in_user_config() {
        user(json!({
            "providers": { "openai": { "base_url": "https://x.test", "api_key_env": "K" } },
            "sandbox": { "mode": "none" },
            "hello": { "disabled": true },
            "bash": { "env_strip": ["TOKEN"] },
            "telemetry": { "otlp": { "endpoint": "http://localhost:4317" } }
        }))
        .expect("user config owns these keys");
    }

    #[test]
    fn a_wrong_json_type_names_the_value_it_found() {
        let error = user(json!({ "model": 5 })).expect_err("model must be an object");
        assert_eq!(
            error.problem(),
            "sets model to a value that is not an object"
        );
        assert!(error.hint().contains("model.default"));

        let missing = user(json!({ "model": { "default": 5 } })).expect_err("not a model id");
        assert_eq!(
            missing.problem(),
            "sets model.default to a number, where a string is expected"
        );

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
        user(json!({ "jobs": { "whatever": ["a"] } })).expect("a plugin validates the rest");
        let reserved =
            user(json!({ "jobs": { "disabled": "yes" } })).expect_err("core reserves disabled");
        assert_eq!(
            reserved.problem(),
            "sets jobs.disabled to a string, where true or false is expected"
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
            let error =
                user(json!({ "model": { "default": written } })).expect_err("not a model id");
            assert!(
                error.problem().contains(named),
                "{} is called {named} in {}",
                written,
                error.problem()
            );
        }
    }
}
