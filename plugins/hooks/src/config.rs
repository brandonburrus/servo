//! Layer-aware parsing of `hooks.handlers`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use regex::Regex;
use serde_json::{Map, Value};
use servo_agent_sdk::{
    ConfigScope, Error, HookPoint, HostContext, PluginConfig, Result, SettingsLayer,
};
use url::Url;

const DEFAULT_TIMEOUT_S: u64 = 30;
const MAX_TIMEOUT_S: u64 = 600;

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
        let mut handlers = Vec::new();
        for layer in layers {
            if layer.scope == ConfigScope::Project && !host.project_trusted() {
                continue;
            }
            handlers.extend(parse_layer(&layer, host)?);
        }
        Ok(Self { handlers })
    }
}

fn parse_layer(layer: &SettingsLayer, host: &HostContext) -> Result<Vec<HandlerEntry>> {
    let file = layer.file.display().to_string();
    let mut handlers = Vec::new();
    for (key, value) in &layer.settings {
        if key != "handlers" {
            return Err(fail(&file, key, "unknown key"));
        }
        let Some(list) = value.as_array() else {
            return Err(fail(&file, "handlers", "expected an array"));
        };
        for (index, item) in list.iter().enumerate() {
            let key = format!("handlers[{index}]");
            handlers.push(parse_handler(item, layer.scope, &file, &key, host)?);
        }
    }
    Ok(handlers)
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
    _host: &HostContext,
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
    let event_name = string(map, "event", file, key)?;
    let event = parse_event(event_name).ok_or_else(|| {
        fail(
            file,
            &format!("{key}.event"),
            &format!("unknown event {event_name}"),
        )
    })?;
    let kind = string(map, "type", file, key)?;
    let timeout_s = match map.get("timeout_s") {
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
    let matcher = match map.get("matcher") {
        None => None,
        Some(Value::String(pattern)) => Some(
            Regex::new(pattern)
                .map_err(|error| fail(file, &format!("{key}.matcher"), &error.to_string()))?,
        ),
        Some(_) => return Err(fail(file, &format!("{key}.matcher"), "expected a string")),
    };
    let transport = match kind {
        "command" => parse_command(map, file, key)?,
        "http" => parse_http(map, file, key)?,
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

fn parse_command(map: &Map<String, Value>, file: &str, key: &str) -> Result<Transport> {
    for forbidden in ["url", "headers"] {
        if map.contains_key(forbidden) {
            return Err(fail(
                file,
                &format!("{key}.{forbidden}"),
                "only an http handler takes this field",
            ));
        }
    }
    let command = string(map, "command", file, key)?;
    if command.is_empty() {
        return Err(fail(
            file,
            &format!("{key}.command"),
            "expected a program path",
        ));
    }
    let path = PathBuf::from(command);
    if !path.is_absolute() {
        return Err(fail(
            file,
            &format!("{key}.command"),
            "expected an absolute program path",
        ));
    }
    let args = match map.get("args") {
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
    })
}

fn parse_http(map: &Map<String, Value>, file: &str, key: &str) -> Result<Transport> {
    for forbidden in ["command", "args"] {
        if map.contains_key(forbidden) {
            return Err(fail(
                file,
                &format!("{key}.{forbidden}"),
                "only a command handler takes this field",
            ));
        }
    }
    let raw = string(map, "url", file, key)?;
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
    match map.get("headers") {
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

fn string<'a>(map: &'a Map<String, Value>, field: &str, file: &str, key: &str) -> Result<&'a str> {
    match map.get(field) {
        Some(Value::String(value)) => Ok(value),
        Some(_) => Err(fail(file, &format!("{key}.{field}"), "expected a string")),
        None => Err(fail(
            file,
            &format!("{key}.{field}"),
            "missing required field",
        )),
    }
}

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
    Some(match name {
        "headless" => HookPoint::Headless,
        "instructions_loaded" => HookPoint::InstructionsLoaded,
        "session_start" => HookPoint::SessionStart,
        "session_end" => HookPoint::SessionEnd,
        "user_message" => HookPoint::UserMessage,
        "turn_end" => HookPoint::TurnEnd,
        "interrupt" => HookPoint::Interrupt,
        "tool_before" => HookPoint::ToolBefore,
        "tool_after" => HookPoint::ToolAfter,
        "pre_compaction" => HookPoint::PreCompaction,
        "post_compaction" => HookPoint::PostCompaction,
        "permission_request" => HookPoint::PermissionRequest,
        "worktree_create" => HookPoint::WorktreeCreate,
        "worktree_remove" => HookPoint::WorktreeRemove,
        "pre_model_switch" => HookPoint::PreModelSwitch,
        "post_model_switch" => HookPoint::PostModelSwitch,
        "mcp_elicitation" => HookPoint::McpElicitation,
        "mcp_elicitation_result" => HookPoint::McpElicitationResult,
        _ => return None,
    })
}
