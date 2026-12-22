//! The key tree a config file must fit into.
//!
//! This build reads a strict subset of the keys the spec defines: a key it does
//! not read is an error rather than a silent no-op, so a typo or a mistaken belief
//! about a setting shows up at startup instead of as puzzling behavior later.
//!
//! The walk produces paths like `providers.openai.base_url` because that is what a
//! person needs to see to fix the file.

use serde_json::Value;
use servo_agent_sdk::ConfigApply;

use super::error::ConfigError;
use ConfigApply::{NextSession, Reload, Restart};
use Scope::{NarrowOnly, Project, TrustGated, UserOnly};

/// The top-level core domains, as [`ROOTS`] lists them. Anything else at the root
/// is a plugin/built-in entry keyed by plugin id, except the documented legacy
/// roots, which get their own hints before plugin lookup.
pub(crate) const CORE_ROOTS: &[&str] = &names::<{ ROOTS.len() }>(ROOTS);

const fn names<const N: usize>(entries: &[Entry]) -> [&'static str; N] {
    let mut names = [""; N];
    let mut index = 0;
    while index < N {
        names[index] = entries[index].name;
        index += 1;
    }
    names
}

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

/// One key of the tree: its name, the shape of its value, what a project file may
/// do with it, and when a change to it reaches a running `servo`. A new key has
/// to state all of them.
pub(super) struct Entry {
    pub(super) name: &'static str,
    pub(super) node: Node,
    pub(super) scope: Scope,
    pub(super) applies: ConfigApply,
}

const fn entry(name: &'static str, scope: Scope, applies: ConfigApply, node: Node) -> Entry {
    Entry {
        name,
        node,
        scope,
        applies,
    }
}

/// What a project file may do with a key. User config may set every key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    /// Refused, trusted or not, along with everything under it.
    UserOnly,
    /// Taken as written; inside a block, each field decides for itself.
    Project,
    /// Taken only where it narrows the user's value. The rule for each such key
    /// is written in `narrow_project_bash` or `narrow_project_sandbox`;
    /// declaring this alone enforces nothing.
    NarrowOnly,
    /// Taken once the project is trusted. `files::strip_gated` knows how to drop
    /// one under a provider or a plugin root, not under another core root.
    TrustGated,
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
    Object(&'static [Entry]),
    /// An object with any keys; these ones, when present, must match.
    OpenObject(&'static [Entry]),
    /// An object whose every value must match the inner node, and shares the
    /// scope and timing of the entry that holds the map.
    Map(&'static Node),
}

/// What a provider or one of its models charges, in USD per million tokens.
const PRICING: Node = Node::Object(&[
    entry("input_per_mtok", UserOnly, Reload, Node::Number),
    entry("output_per_mtok", UserOnly, Reload, Node::Number),
]);

/// Whether to cache a prefix, and what a cache read and write cost in USD per
/// million tokens.
const CACHING: Node = Node::Object(&[
    entry("mode", UserOnly, Reload, Node::String),
    entry("read_per_mtok", UserOnly, Reload, Node::Number),
    entry("write_per_mtok", UserOnly, Reload, Node::Number),
]);

/// The `capabilities` block, which a provider and a model each take.
const CAPABILITIES: Node = Node::Object(&[
    entry(
        "reasoning",
        UserOnly,
        Reload,
        // `echo` is Any, so a boolean or a misspelled token gets the extractor's
        // hint naming the four echo shapes rather than only "a string".
        Node::Object(&[
            entry("efforts", UserOnly, Reload, Node::Strings),
            entry("echo", UserOnly, Reload, Node::Any),
        ]),
    ),
    entry("parts", UserOnly, Reload, Node::Strings),
    entry("system_role", UserOnly, Reload, Node::String),
    entry("request_params", UserOnly, Reload, Node::Strings),
]);

/// The typed request knobs a model profile sends. Only a model has them.
const REQUEST: Node = Node::Object(&[
    entry("tool_choice", UserOnly, Reload, Node::String),
    entry("parallel_tool_calls", UserOnly, Reload, Node::Bool),
    entry("response_format", UserOnly, Reload, Node::Any),
    entry("strict_tools", UserOnly, Reload, Node::Bool),
    entry("max_completion_tokens", UserOnly, Reload, Node::Integer),
    entry("seed", UserOnly, Reload, Node::Any),
]);

const MODEL_PROFILE: Node = Node::Object(&[
    entry("capabilities", UserOnly, Reload, CAPABILITIES),
    entry("request", UserOnly, Reload, REQUEST),
    entry("default_reasoning_effort", UserOnly, Reload, Node::String),
    entry("context_window", UserOnly, Reload, Node::Integer),
    entry("pricing", UserOnly, Reload, PRICING),
    entry("caching", UserOnly, Reload, CACHING),
]);

const PROVIDER: Node = Node::Object(&[
    entry("api", UserOnly, Reload, Node::String),
    entry("base_url", UserOnly, Reload, Node::String),
    entry("api_key_env", UserOnly, Reload, Node::String),
    entry("api_key_secret", UserOnly, Reload, Node::String),
    entry("extra_body", TrustGated, Reload, Node::OpenObject(&[])),
    entry("headers", UserOnly, Reload, Node::Map(&Node::String)),
    entry("pricing", UserOnly, Reload, PRICING),
    entry("capabilities", UserOnly, Reload, CAPABILITIES),
    entry("caching", UserOnly, Reload, CACHING),
    entry("models", Project, Reload, Node::Map(&MODEL_PROFILE)),
]);

/// Top-level plugin/built-in entry: host-reserved keys are typed here, the rest
/// of the block belongs to the plugin and waits for trust.
static PLUGIN: Entry = entry(
    "<id>",
    TrustGated,
    Reload,
    Node::OpenObject(&[
        entry("disabled", UserOnly, Reload, Node::Bool),
        entry("hook_timeout_s", UserOnly, Reload, Node::Integer),
    ]),
);

const TUI: Node = Node::Object(&[
    entry("bash_verbosity", Project, NextSession, Node::String),
    entry("transcript_verbosity", Project, NextSession, Node::String),
    entry("submit_while_running", UserOnly, NextSession, Node::String),
    entry("disabled", UserOnly, NextSession, Node::Bool),
    entry("hook_timeout_s", UserOnly, Reload, Node::Integer),
]);

const MODEL: Node = Node::Object(&[
    entry("default", Project, NextSession, Node::String),
    entry("summarizer", Project, Reload, Node::String),
    entry("decision", Project, Reload, Node::String),
]);

const BUDGETS: Node = Node::Object(&[entry(
    "system_prompt_warn_limit",
    Project,
    Reload,
    Node::Integer,
)]);

const SANDBOX: Node = Node::Object(&[
    entry("disabled", UserOnly, Reload, Node::Bool),
    entry("hook_timeout_s", UserOnly, Reload, Node::Integer),
    entry("mode", NarrowOnly, Reload, Node::String),
    entry("read_deny", NarrowOnly, Reload, Node::Strings),
    entry("env_allow", NarrowOnly, Reload, Node::Strings),
    entry(
        "network",
        Project,
        Reload,
        Node::Object(&[
            entry("mode", NarrowOnly, Reload, Node::String),
            entry("allow", NarrowOnly, Reload, Node::Strings),
            entry("deny", NarrowOnly, Reload, Node::Strings),
        ]),
    ),
]);

const BASH: Node = Node::Object(&[
    entry("default_timeout_s", NarrowOnly, Reload, Node::Integer),
    entry("max_timeout_s", NarrowOnly, Reload, Node::Integer),
    entry("inline_output_bytes", NarrowOnly, Reload, Node::Integer),
    entry("inline_output_lines", NarrowOnly, Reload, Node::Integer),
    entry("max_output_bytes", NarrowOnly, Reload, Node::Integer),
    entry("env_strip", UserOnly, Reload, Node::Strings),
]);

const TELEMETRY: Node = Node::Object(&[entry(
    "otlp",
    UserOnly,
    Restart,
    Node::Object(&[
        entry("endpoint", UserOnly, Restart, Node::String),
        entry("protocol", UserOnly, Restart, Node::String),
        entry("include_content", UserOnly, NextSession, Node::Bool),
    ]),
)]);

const LOGGING: Node = Node::Object(&[
    entry("level", UserOnly, NextSession, Node::String),
    entry("include_content", UserOnly, NextSession, Node::Bool),
]);

const SESSION: Node = Node::Object(&[entry("auto_title", Project, NextSession, Node::Bool)]);

const TRUST: Node = Node::Object(&[entry("deny_behavior", UserOnly, Restart, Node::String)]);

const PERMISSIONS: Node = Node::Object(&[entry(
    "approval",
    UserOnly,
    Reload,
    Node::Object(&[
        entry("headless", UserOnly, Reload, Node::String),
        entry("roots", UserOnly, Reload, Node::Strings),
        entry("hosts", UserOnly, Reload, Node::Strings),
    ]),
)]);

/// Every core domain.
const ROOTS: &[Entry] = &[
    entry("model", Project, NextSession, MODEL),
    entry("providers", Project, Reload, Node::Map(&PROVIDER)),
    entry("budgets", Project, Reload, BUDGETS),
    entry("bash", Project, Reload, BASH),
    entry("sandbox", Project, Reload, SANDBOX),
    entry("tui", Project, NextSession, TUI),
    // Opaque by design: nothing inside it is validated.
    entry("experimental", UserOnly, Restart, Node::OpenObject(&[])),
    entry("telemetry", UserOnly, Restart, TELEMETRY),
    entry("logging", UserOnly, NextSession, LOGGING),
    entry("trust", UserOnly, Restart, TRUST),
    entry("permissions", UserOnly, Reload, PERMISSIONS),
    entry("session", Project, NextSession, SESSION),
    // The name of the theme to draw with; what it names is checked where it is read.
    entry("theme", UserOnly, Restart, Node::String),
];

/// The `mcp` plugin block, whose per-server keys that the tree names state
/// their own scope and timing. The plugin checks the values.
static MCP: Entry = entry(
    "mcp",
    TrustGated,
    Reload,
    Node::OpenObject(&[
        entry("disabled", UserOnly, Reload, Node::Bool),
        entry("hook_timeout_s", UserOnly, Reload, Node::Integer),
        entry(
            "servers",
            TrustGated,
            Reload,
            Node::Map(&Node::OpenObject(&[entry(
                "timeout_s",
                TrustGated,
                Reload,
                Node::Integer,
            )])),
        ),
    ]),
);

fn find<'a>(entries: &'a [Entry], name: &str) -> Option<&'a Entry> {
    entries.iter().find(|entry| entry.name == name)
}

/// The entry for a top-level key: a core domain, or else any plugin id. `None`
/// for a root core reserves but no longer reads.
fn root_entry(root: &str) -> Option<&'static Entry> {
    find(ROOTS, root).or_else(|| match root {
        "mcp" => Some(&MCP),
        _ => (!is_reserved_root(root)).then_some(&PLUGIN),
    })
}

/// The deepest entry `key` reaches: a segment the tree does not name stays with
/// the entry above it.
pub(super) fn deepest(key: &[String]) -> Option<&'static Entry> {
    let (root, rest) = key.split_first()?;
    let mut entry = root_entry(root)?;
    let mut node = &entry.node;
    for segment in rest {
        match node {
            Node::Object(fields) | Node::OpenObject(fields) => match find(fields, segment) {
                Some(field) => (entry, node) = (field, &field.node),
                None => break,
            },
            Node::Map(inner) => node = inner,
            _ => break,
        }
    }
    Some(entry)
}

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
    let Some(entry) = root_entry(root) else {
        return Err(not_a_key(key, &[]));
    };
    locate_in(&entry.node, rest, key, 1)?;
    Ok(if CORE_ROOTS.contains(&root.as_str()) {
        KeyOwner::Core
    } else {
        KeyOwner::Plugin(root.clone())
    })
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
        Node::Object(fields) => match find(fields, segment) {
            Some(field) => &field.node,
            None => {
                let names: Vec<&str> = fields.iter().map(|field| field.name).collect();
                return Err(not_a_key(&key[..=depth], &names));
            }
        },
        Node::OpenObject(reserved) => match find(reserved, segment) {
            Some(field) => &field.node,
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
    let gated_core = check_project_security(root, source)?;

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
    gated.extend(gated_core);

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
        // Core roots, including provider `extra_body`, were shape-checked by
        // `scan_project`; only plugin/built-in blocks wait for trust.
        if id == "providers" {
            continue;
        }
        if let Some(block) = root.get(id) {
            walk(block, &PLUGIN.node, id, source)?;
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

/// Reject keys a project may never set, trusted or not, in document order, and
/// return the core key paths that need trust.
fn check_project_security(
    root: &serde_json::Map<String, Value>,
    source: &std::path::Path,
) -> Result<Vec<Vec<String>>, ConfigError> {
    let mut gated = Vec::new();
    for (key, value) in root {
        let mut path = vec![key.clone()];
        if let Some(entry) = find(ROOTS, key) {
            check_project_entry(entry, value, &mut path, source, &mut gated)?;
        } else if is_project_plugin_root(key) {
            // `scan_project` gates the block; only its host-owned fields are
            // refused here.
            check_project_fields(&PLUGIN.node, value, &mut path, source, &mut gated)?;
        }
    }
    Ok(gated)
}

fn check_project_entry(
    entry: &Entry,
    value: &Value,
    path: &mut Vec<String>,
    source: &std::path::Path,
    gated: &mut Vec<Vec<String>>,
) -> Result<(), ConfigError> {
    match entry.scope {
        Scope::UserOnly => Err(user_only_error(source, &refused_key(path, value))),
        Scope::TrustGated => {
            gated.push(path.clone());
            Ok(())
        }
        Scope::Project | Scope::NarrowOnly => {
            check_project_fields(&entry.node, value, path, source, gated)
        }
    }
}

fn check_project_fields(
    node: &Node,
    value: &Value,
    path: &mut Vec<String>,
    source: &std::path::Path,
    gated: &mut Vec<Vec<String>>,
) -> Result<(), ConfigError> {
    // A value of the wrong type is `walk`'s to report.
    let Some(map) = value.as_object() else {
        return Ok(());
    };
    for (name, child) in map {
        path.push(name.clone());
        match node {
            Node::Object(fields) | Node::OpenObject(fields) => {
                if let Some(field) = find(fields, name) {
                    check_project_entry(field, child, path, source, gated)?;
                }
            }
            Node::Map(inner) => check_project_fields(inner, child, path, source, gated)?,
            _ => {}
        }
        path.pop();
    }
    Ok(())
}

/// The key a refusal names: the entry that is the user's, except that `logging`
/// and `telemetry` name the setting a file reached for inside them.
fn refused_key(path: &[String], value: &Value) -> String {
    let key = path.join(".");
    match value.as_object().and_then(|map| map.keys().next()) {
        Some(field) if matches!(key.as_str(), "logging" | "telemetry") => join(&key, field),
        _ => key,
    }
}

fn is_project_plugin_root(key: &str) -> bool {
    !CORE_ROOTS.contains(&key) && !LEGACY_ROOTS.contains(&key) && !WRAPPER_ROOTS.contains(&key)
}

fn user_only_error(source: &std::path::Path, key: &str) -> ConfigError {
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
        let node = match find(ROOTS, key) {
            Some(entry) => &entry.node,
            // Keybinds and a relocated reasoning root are rejected with hints,
            // never treated as plugin ids.
            None if LEGACY_ROOTS.contains(&key.as_str()) => {
                return Err(unknown_key("", key, &[], source));
            }
            // Every other root is a plugin/built-in entry keyed by id.
            None if include_plugins => &PLUGIN.node,
            None => continue,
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
                match find(fields, key) {
                    Some(field) => {
                        walk(child, &field.node, &join(path, key), source)?;
                    }
                    None => {
                        return Err(unknown_key(
                            path,
                            key,
                            &fields.iter().map(|field| field.name).collect::<Vec<_>>(),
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
                if let Some(field) = find(reserved, key) {
                    walk(child, &field.node, &join(path, key), source)?;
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
             `rules: [{ command, decision }]`; only `permissions.approval.headless`, \
             `permissions.approval.roots`, and `permissions.approval.hosts` are read",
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
mod tests;
