//! Layer-aware parsing of `hooks.handlers`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use regex::Regex;
#[cfg(feature = "schema")]
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use servo_agent_sdk::{
    CommandHook, ConfigScope, Error, HookPoint, HostContext, OutsideSandbox, PluginConfig, Result,
    SettingsLayer,
};
use url::Url;

const DEFAULT_TIMEOUT_S: u64 = 30;
const MAX_TIMEOUT_S: u64 = 600;

/// The events a handler may name, as config spells them.
const EVENTS: [(&str, HookPoint); 19] = [
    ("headless", HookPoint::Headless),
    ("instructions_loaded", HookPoint::InstructionsLoaded),
    ("session_start", HookPoint::SessionStart),
    ("session_end", HookPoint::SessionEnd),
    ("user_message", HookPoint::UserMessage),
    ("pre_turn_end", HookPoint::PreTurnEnd),
    ("turn_end", HookPoint::TurnEnd),
    ("interrupt", HookPoint::Interrupt),
    ("tool_before", HookPoint::ToolBefore),
    ("tool_after", HookPoint::ToolAfter),
    ("pre_compaction", HookPoint::PreCompaction),
    ("post_compaction", HookPoint::PostCompaction),
    ("permission_request", HookPoint::PermissionRequest),
    ("worktree_create", HookPoint::WorktreeCreate),
    ("worktree_remove", HookPoint::WorktreeRemove),
    ("pre_model_switch", HookPoint::PreModelSwitch),
    ("post_model_switch", HookPoint::PostModelSwitch),
    ("mcp_elicitation", HookPoint::McpElicitation),
    ("mcp_elicitation_result", HookPoint::McpElicitationResult),
];

/// One active handler entry.
#[derive(Clone, Debug)]
pub(crate) struct HandlerEntry {
    /// Whose config wrote it. The command line is the user's.
    pub scope: ConfigScope,
    pub event: HookPoint,
    pub matcher: Option<Regex>,
    pub timeout: Duration,
    pub transport: Transport,
}

#[derive(Clone, Debug)]
pub(crate) enum Transport {
    Command {
        command: PathBuf,
        args: Vec<String>,
        /// Whether it runs as any program of the owner's, and not as the model's commands.
        outside: bool,
    },
    Http {
        url: Url,
        headers: BTreeMap<String, HeaderSource>,
    },
}

#[derive(Clone, Debug)]
pub(crate) enum HeaderSource {
    Literal(String),
    Secret(String),
}

/// The `hooks` block as one file writes it.
#[derive(Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct BlockKeys {
    /// Commands and HTTP requests run at points of a session's life.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<HandlerKeys>"))]
    handlers: Option<Value>,
    /// Which programs of a project's handlers run outside the sandbox: their paths, by the
    /// folder of the project. User config only.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "BTreeMap<String, Vec<String>>"))]
    outside_sandbox: Option<Value>,
}

// A value stays raw JSON until it is checked, so a refusal names the file and key in
// the plugin's own words.
/// One handler: a command or an HTTP request run when its event happens.
#[derive(Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "schema", schemars(extend("required" = ["event", "type"])))]
struct HandlerKeys {
    /// The point of a session's life the handler runs at.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "event_schema"))]
    event: Option<Value>,
    /// Whether the handler runs a program or sends a request.
    #[serde(rename = "type", deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "String", extend("enum" = ["command", "http"])))]
    kind: Option<Value>,
    /// The program a `command` handler runs, as an absolute path or by its name on `PATH`. No
    /// shell reads it.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    command: Option<Value>,
    /// The arguments of a `command` handler's program.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<String>"))]
    args: Option<Value>,
    /// Where an `http` handler posts: an `https` URL, or `http` to this machine.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    url: Option<Value>,
    /// Headers of an `http` handler: each a string, or a stored secret by name.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "headers_schema"))]
    headers: Option<Value>,
    /// A regular expression the event's subject has to match.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    matcher: Option<Value>,
    /// Seconds the handler may take.
    #[serde(deserialize_with = "written")]
    #[cfg_attr(feature = "schema", schemars(
        with = "u64",
        range(min = 1, max = MAX_TIMEOUT_S),
        extend("default" = DEFAULT_TIMEOUT_S)
    ))]
    timeout_s: Option<Value>,
}

#[cfg(feature = "schema")]
fn event_schema(_: &mut SchemaGenerator) -> Schema {
    json_schema!({ "type": "string", "enum": EVENTS.map(|(name, _)| name) })
}

#[cfg(feature = "schema")]
fn headers_schema(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": "object",
        "additionalProperties": {
            "anyOf": [
                { "type": "string" },
                {
                    "type": "object",
                    "properties": { "secret": { "type": "string" } },
                    "required": ["secret"],
                    "additionalProperties": false,
                },
            ],
        },
    })
}

/// A key written as `null` holds a wrong value; only a key left out is missing.
fn written<'de, D: Deserializer<'de>>(value: D) -> std::result::Result<Option<Value>, D::Error> {
    Value::deserialize(value).map(Some)
}

#[derive(Debug, Default)]
pub(crate) struct Settings {
    pub handlers: Vec<HandlerEntry>,
}

impl Settings {
    pub(crate) fn read(config: &PluginConfig) -> Result<Self> {
        let host = config.host();
        let supplied = config
            .extension::<Vec<SettingsLayer>>()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let layers: Vec<SettingsLayer> = if supplied.is_empty() {
            vec![SettingsLayer::new(
                ConfigScope::User,
                PathBuf::new(),
                config.settings().clone(),
            )]
        } else {
            supplied.to_vec()
        };
        let mut outside = OutsideSandbox::default();
        for layer in layers.iter().filter(|it| it.scope != ConfigScope::Project) {
            if let Some(value) = layer.settings.get(OUTSIDE) {
                outside = parse_outside(value, &layer.file.display().to_string())?;
            }
        }
        let mut handlers = Vec::new();
        for layer in layers {
            if layer.scope == ConfigScope::Project && !host.project_trusted() {
                continue;
            }
            handlers.extend(parse_layer(&layer, host, &outside)?);
        }
        Ok(Self { handlers })
    }

    /// The programs that run whatever the event is about.
    pub(crate) fn programs(&self) -> Vec<CommandHook> {
        let run = self.handlers.iter().filter_map(|entry| {
            let Transport::Command { command, args, .. } = &entry.transport else {
                return None;
            };
            let named = EVENTS.iter().find(|(_, event)| *event == entry.event)?.0;
            let command = command.to_string_lossy();
            let hook = CommandHook::new(named, command, args.clone());
            entry.matcher.is_none().then_some(hook)
        });
        run.collect()
    }
}

/// The setting that names what of a project runs outside the sandbox.
pub(crate) const OUTSIDE: &str = "outside_sandbox";

fn parse_outside(value: &Value, file: &str) -> Result<OutsideSandbox> {
    let outside = OutsideSandbox::deserialize(value).map_err(|_| {
        let problem = "expected an object of lists of program paths, by project folder";
        fail(file, OUTSIDE, problem)
    })?;
    match outside.unusable() {
        None => Ok(outside),
        Some(folder) => {
            let problem = format!("{folder} must be an absolute path or start with ~/");
            Err(fail(file, OUTSIDE, &problem))
        }
    }
}

fn parse_layer(
    layer: &SettingsLayer,
    host: &HostContext,
    outside: &OutsideSandbox,
) -> Result<Vec<HandlerEntry>> {
    let file = layer.file.display().to_string();
    if let Some(key) = layer
        .settings
        .keys()
        .find(|key| *key != "handlers" && *key != OUTSIDE)
    {
        return Err(fail(&file, key, "unknown key"));
    }
    let block = BlockKeys::deserialize(Value::Object(layer.settings.clone()))
        .map_err(|error| fail(&file, "handlers", &error.to_string()))?;
    let Some(value) = block.handlers else {
        return Ok(Vec::new());
    };
    let Some(list) = value.as_array() else {
        return Err(fail(&file, "handlers", "expected an array"));
    };
    list.iter()
        .enumerate()
        .map(|(index, item)| {
            let key = format!("handlers[{index}]");
            parse_handler(item, layer.scope, &file, &key, host, outside)
        })
        .collect()
}

fn fail(file: &str, key: &str, problem: &str) -> Error {
    let place = if file.is_empty() {
        key.to_owned()
    } else {
        format!("{file}: {key}")
    };
    Error::Invalid(format!("hooks config {place}: {problem}"))
}

fn parse_handler(
    value: &Value,
    scope: ConfigScope,
    file: &str,
    key: &str,
    host: &HostContext,
    outside: &OutsideSandbox,
) -> Result<HandlerEntry> {
    let Some(map) = value.as_object() else {
        return Err(fail(file, key, "expected an object"));
    };
    let allowed = [
        "event",
        "type",
        "command",
        "args",
        "url",
        "headers",
        "matcher",
        "timeout_s",
    ];
    for field in map.keys() {
        if !allowed.contains(&field.as_str()) {
            return Err(fail(file, &format!("{key}.{field}"), "unknown key"));
        }
    }
    let entry =
        HandlerKeys::deserialize(value).map_err(|error| fail(file, key, &error.to_string()))?;
    let event_name = string(entry.event.as_ref(), "event", file, key)?;
    let event = parse_event(event_name).ok_or_else(|| {
        fail(
            file,
            &format!("{key}.event"),
            &format!("unknown event {event_name}"),
        )
    })?;
    let kind = string(entry.kind.as_ref(), "type", file, key)?;
    let timeout_s = match &entry.timeout_s {
        None => DEFAULT_TIMEOUT_S,
        Some(Value::Number(number)) => number
            .as_u64()
            .filter(|seconds| (1..=MAX_TIMEOUT_S).contains(seconds))
            .ok_or_else(|| {
                fail(
                    file,
                    &format!("{key}.timeout_s"),
                    &format!("expected an integer from 1 to {MAX_TIMEOUT_S}"),
                )
            })?,
        Some(_) => {
            return Err(fail(
                file,
                &format!("{key}.timeout_s"),
                &format!("expected an integer from 1 to {MAX_TIMEOUT_S}"),
            ));
        }
    };
    let matcher = match &entry.matcher {
        None => None,
        Some(Value::String(pattern)) => Some(
            Regex::new(pattern)
                .map_err(|error| fail(file, &format!("{key}.matcher"), &error.to_string()))?,
        ),
        Some(_) => return Err(fail(file, &format!("{key}.matcher"), "expected a string")),
    };
    let transport = match kind {
        "command" => {
            let is_outside =
                |program: &str| scope != ConfigScope::Project || outside.has(host, program);
            parse_command(&entry, is_outside, file, key)?
        }
        "http" => parse_http(&entry, scope, file, key)?,
        other => {
            return Err(fail(
                file,
                &format!("{key}.type"),
                &format!("unknown type {other}; expected command or http"),
            ));
        }
    };
    Ok(HandlerEntry {
        scope,
        event,
        matcher,
        timeout: Duration::from_secs(timeout_s),
        transport,
    })
}

fn parse_command(
    entry: &HandlerKeys,
    is_outside: impl Fn(&str) -> bool,
    file: &str,
    key: &str,
) -> Result<Transport> {
    for (forbidden, value) in [("url", &entry.url), ("headers", &entry.headers)] {
        if value.is_some() {
            return Err(fail(
                file,
                &format!("{key}.{forbidden}"),
                "only an http handler takes this field",
            ));
        }
    }
    let command = string(entry.command.as_ref(), "command", file, key)?;
    if command.is_empty() {
        return Err(fail(
            file,
            &format!("{key}.command"),
            "expected a program path",
        ));
    }
    let path = PathBuf::from(command);
    let is_name = Path::new(command).file_name() == Some(path.as_os_str());
    if !path.is_absolute() && !is_name {
        return Err(fail(
            file,
            &format!("{key}.command"),
            "expected an absolute program path, or the name of a program on PATH",
        ));
    }
    let args = match &entry.args {
        None => Vec::new(),
        Some(Value::Array(items)) => {
            let mut args = Vec::with_capacity(items.len());
            for item in items {
                let Some(arg) = item.as_str() else {
                    return Err(fail(file, &format!("{key}.args"), "expected a string list"));
                };
                args.push(arg.to_owned());
            }
            args
        }
        Some(_) => {
            return Err(fail(file, &format!("{key}.args"), "expected a string list"));
        }
    };
    Ok(Transport::Command {
        command: path,
        args,
        outside: is_outside(command),
    })
}

fn parse_http(entry: &HandlerKeys, scope: ConfigScope, file: &str, key: &str) -> Result<Transport> {
    for (forbidden, value) in [("command", &entry.command), ("args", &entry.args)] {
        if value.is_some() {
            return Err(fail(
                file,
                &format!("{key}.{forbidden}"),
                "only a command handler takes this field",
            ));
        }
    }
    let raw = string(entry.url.as_ref(), "url", file, key)?;
    let url =
        Url::parse(raw).map_err(|error| fail(file, &format!("{key}.url"), &error.to_string()))?;
    let secure = match url.scheme() {
        "https" => true,
        "http" => matches!(
            url.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
        ),
        _ => false,
    };
    if !secure {
        return Err(fail(
            file,
            &format!("{key}.url"),
            "expected an https URL or loopback http URL",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(fail(
            file,
            &format!("{key}.url"),
            "credentials in the URL are not allowed; use headers",
        ));
    }
    let mut headers = BTreeMap::new();
    match &entry.headers {
        None => {}
        Some(Value::Object(entries)) => {
            for (name, value) in entries {
                reqwest::header::HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
                    fail(file, &format!("{key}.headers.{name}"), &error.to_string())
                })?;
                let source = match value {
                    Value::String(literal) => HeaderSource::Literal(literal.clone()),
                    Value::Object(secret) if secret.len() == 1 => {
                        let Some(Value::String(logical)) = secret.get("secret") else {
                            return Err(fail(
                                file,
                                &format!("{key}.headers.{name}"),
                                "expected a string or { \"secret\": \"<name>\" }",
                            ));
                        };
                        if !is_valid_secret_name(logical) {
                            return Err(fail(
                                file,
                                &format!("{key}.headers.{name}"),
                                "invalid secret name",
                            ));
                        }
                        // Trust in a project is no permission to send it any stored secret.
                        if scope == ConfigScope::Project
                            && !PROJECT_SECRETS
                                .iter()
                                .any(|start| logical.starts_with(start))
                        {
                            return Err(fail(
                                file,
                                &format!("{key}.headers.{name}"),
                                &format!(
                                    "a project's hook can only name a secret that starts with {}",
                                    PROJECT_SECRETS.join(" or ")
                                ),
                            ));
                        }
                        HeaderSource::Secret(logical.clone())
                    }
                    _ => {
                        return Err(fail(
                            file,
                            &format!("{key}.headers.{name}"),
                            "expected a string or { \"secret\": \"<name>\" }",
                        ));
                    }
                };
                headers.insert(name.clone(), source);
            }
        }
        Some(_) => {
            return Err(fail(file, &format!("{key}.headers"), "expected an object"));
        }
    }
    Ok(Transport::Http { url, headers })
}

fn string<'a>(value: Option<&'a Value>, field: &str, file: &str, key: &str) -> Result<&'a str> {
    match value {
        Some(Value::String(value)) => Ok(value),
        Some(_) => Err(fail(file, &format!("{key}.{field}"), "expected a string")),
        None => Err(fail(
            file,
            &format!("{key}.{field}"),
            "missing required field",
        )),
    }
}

/// How the stored secrets begin that the hooks of a project can name.
const PROJECT_SECRETS: [&str; 2] = ["hooks-", "hooks/"];

fn is_valid_secret_name(name: &str) -> bool {
    (1..=200).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
        && !name.starts_with('/')
        && !name.ends_with('/')
        && !name.contains("//")
}

fn parse_event(name: &str) -> Option<HookPoint> {
    EVENTS
        .iter()
        .find(|(event, _)| *event == name)
        .map(|(_, point)| *point)
}
