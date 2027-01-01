//! What a project file may do to a user setting: narrow it, never widen it.

use super::permissions::Block;
use super::*;

/// A project file may only lower the bash limits it shares with the user's
/// configuration and the defaults: a repository cannot give its agent more time or
/// a wider output window than the person allowed. `bash.env_strip` is refused
/// outright as user-only, and command-line overrides are applied after this check.
pub(super) fn narrow_project_bash(
    layer: &mut Value,
    base: &Value,
    source: &Path,
) -> Result<(), ConfigError> {
    let Some(bash) = layer.get("bash").and_then(Value::as_object) else {
        return Ok(());
    };
    let defaults = BashConfig::default();
    let base_bash = base.get("bash");
    let limits = [
        ("default_timeout_s", defaults.default_timeout_s),
        ("max_timeout_s", defaults.max_timeout_s),
        ("inline_output_bytes", defaults.inline_output_bytes as u64),
        ("inline_output_lines", defaults.inline_output_lines as u64),
        ("max_output_bytes", defaults.max_output_bytes as u64),
    ];
    for (key, default) in limits {
        let Some(requested) = bash.get(key).and_then(Value::as_u64) else {
            continue;
        };
        let effective = base_bash
            .and_then(|block| block.get(key))
            .and_then(Value::as_u64)
            .unwrap_or(default);
        if requested > effective {
            return Err(ConfigError::file(
                source,
                format!(
                    "sets bash.{key} to {requested}, which raises the limit of {effective} already in effect"
                ),
                format!(
                    "remove bash.{key} from this project file, or set it in ~/.servo/config.json"
                ),
            ));
        }
    }
    Ok(())
}

/// A project may add to what is refused or asked about, and nothing it says may
/// let a command run that would not run without it. That holds before the project
/// is trusted too, because it can only cost the person a question.
pub(super) fn narrow_project_permissions(
    layer: &Value,
    base: &Value,
    source: &Path,
) -> Result<(), ConfigError> {
    let project = Block::of(layer, source);
    // A value the person's own file got wrong is reported against that file, when
    // the settings are read.
    let effective = base
        .pointer("/permissions/mode")
        .and_then(Value::as_str)
        .and_then(PermissionMode::parse)
        .unwrap_or(PermissionsConfig::DEFAULT_MODE);
    if project.mode()? == Some(PermissionMode::Auto) {
        return Err(ConfigError::file(
            source,
            "sets permissions.mode to auto, which only user config may choose",
            "set permissions.mode to manual in this project file, or remove it: auto sends \
             messages and commands to a model of the user's",
        ));
    }
    if let Some(mode) = project.mode()?
        && mode < effective
    {
        return Err(ConfigError::file(
            source,
            format!(
                "sets permissions.mode to {}, which is looser than {}",
                mode.as_str(),
                effective.as_str()
            ),
            "remove permissions.mode from this project file, or set it in ~/.servo/config.json",
        ));
    }
    let listed = base
        .pointer("/permissions/read_only_commands")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if project.read_only_commands()? == Some(true) && !listed {
        return Err(ConfigError::file(
            source,
            "sets permissions.read_only_commands to true, which turns on a list that is off",
            "remove permissions.read_only_commands from this project file, or set it in \
             ~/.servo/config.json",
        ));
    }
    let commands = project.commands(true)?.into_iter();
    let files = project.files()?.into_iter();
    let sites = project.sites()?.into_iter();
    let is_allow = |verdict| verdict == PermissionVerdict::Allow;
    let allowed = commands
        .map(|(key, rule)| (key, is_allow(rule.verdict)))
        .chain(files.map(|(key, file)| (key, is_allow(file.rule.verdict))))
        .chain(sites.map(|(key, site)| (key, site.is_allowed)))
        .find(|(_, is_allowed)| *is_allowed);
    if let Some((key, _)) = allowed {
        let key = keys::display(&key);
        return Err(ConfigError::file(
            source,
            format!("sets {key} to allow, which only user config may do"),
            format!("remove it, or set {key} in ~/.servo/config.json"),
        ));
    }
    Ok(())
}

/// Fold a project file's `sandbox` block into the effective one only where it
/// narrows it: a confined executor may replace `none`, the network mode may only
/// move toward `off`, an allow rule must sit inside a user allow rule, and a
/// project deny rule is added to the user's.
pub(super) fn narrow_project_sandbox(
    layer: &mut Value,
    base: &Value,
    origins: &Origins,
    source: &Path,
) -> Result<(), ConfigError> {
    let Some(sandbox) = layer.get_mut("sandbox") else {
        return Ok(());
    };
    let Some(sandbox_map) = sandbox.as_object_mut() else {
        return Ok(());
    };
    let is_mode_stated = base.pointer("/sandbox/network/mode").is_some();
    let base = extract::extract_sandbox(base, origins)?;

    narrow_project_sandbox_mode(sandbox_map, &base.mode, source)?;
    add_project_read_deny(sandbox_map, &base.read_deny, source)?;
    check_project_env_allow(sandbox_map, &base.env_allow, source)?;
    match sandbox_map
        .get_mut("network")
        .and_then(Value::as_object_mut)
    {
        Some(network) => narrow_project_network(network, &base.network, is_mode_stated, source),
        None => Ok(()),
    }
}

/// A project may confine a user who allows no containment, and change nothing else.
pub(super) fn narrow_project_sandbox_mode(
    sandbox_map: &serde_json::Map<String, Value>,
    effective: &str,
    source: &Path,
) -> Result<(), ConfigError> {
    if let Some(mode) = sandbox_map.get("mode").and_then(Value::as_str)
        && mode != effective
    {
        if effective == DEFAULT_SANDBOX_MODE && mode != DEFAULT_SANDBOX_MODE {
            // Choosing containment where the user allowed none is narrower.
        } else if mode == DEFAULT_SANDBOX_MODE {
            return Err(ConfigError::file(
                source,
                format!(
                    "sets sandbox.mode from {} to none, which weakens the sandbox",
                    effective
                ),
                "remove sandbox.mode from this project file, or set it in ~/.servo/config.json",
            ));
        } else {
            return Err(ConfigError::file(
                source,
                format!(
                    "sets sandbox.mode to {mode}, which changes the user's confined executor {}",
                    effective
                ),
                "remove sandbox.mode from this project file, or set it in ~/.servo/config.json",
            ));
        }
    }
    Ok(())
}

/// The project's read denials are added to the user's.
pub(super) fn add_project_read_deny(
    sandbox_map: &mut serde_json::Map<String, Value>,
    effective: &[String],
    source: &Path,
) -> Result<(), ConfigError> {
    if let Some(values) = sandbox_map.get("read_deny") {
        let mut combined = effective.to_vec();
        for value in parse_project_strings(values, source, "sandbox.read_deny")? {
            if !combined.contains(&value) {
                combined.push(value);
            }
        }
        sandbox_map.insert(
            "read_deny".to_owned(),
            Value::Array(combined.into_iter().map(Value::String).collect()),
        );
    }
    Ok(())
}

/// Every variable a project passes through must be one the user already does.
pub(super) fn check_project_env_allow(
    sandbox_map: &serde_json::Map<String, Value>,
    effective: &[String],
    source: &Path,
) -> Result<(), ConfigError> {
    if let Some(values) = sandbox_map.get("env_allow") {
        for pattern in parse_project_strings(values, source, "sandbox.env_allow")? {
            let covered = if let Some(prefix) = pattern.strip_suffix('*') {
                effective.iter().any(|allowed| {
                    allowed
                        .strip_suffix('*')
                        .is_some_and(|allowed| prefix.starts_with(allowed))
                })
            } else {
                servo_agent_plugin_sdk::env_allowed(&pattern, effective)
            };
            if !covered {
                return Err(ConfigError::file(
                    source,
                    format!(
                        "sets sandbox.env_allow to {pattern}, which is not inside the user allowlist"
                    ),
                    "remove it, or add it to sandbox.env_allow in ~/.servo/config.json",
                ));
            }
        }
    }
    Ok(())
}

/// The network mode may only move toward `off`, an allow rule must sit inside a
/// user allow rule, and deny rules accumulate.
///
/// The user's own allow rules stay wherever the project's are not what limits the network,
/// so that they are in effect again when the user turns the allowlist on.
pub(super) fn narrow_project_network(
    network: &mut serde_json::Map<String, Value>,
    effective: &NetworkPolicy,
    is_mode_stated: bool,
    source: &Path,
) -> Result<(), ConfigError> {
    for field in ["listen", "connect"] {
        if network.contains_key(field) {
            return Err(ConfigError::file(
                source,
                format!("only user config may set sandbox.network.{field}"),
                format!(
                    "remove sandbox.network.{field} from this project file, or set it in ~/.servo/config.json"
                ),
            ));
        }
    }
    let requested = match network.get("mode").and_then(Value::as_str) {
        Some(text) => {
            let Some(mode) = NetworkMode::parse(text) else {
                return Err(ConfigError::file(
                    source,
                    format!("sandbox.network.mode is {text}, which is not a network mode"),
                    "use one of: off, allowlist, open",
                ));
            };
            Some((text.to_owned(), mode))
        }
        None => None,
    };
    if let Some((text, mode)) = &requested
        && network_rank(*mode) > network_rank(effective.mode)
    {
        return Err(ConfigError::file(
            source,
            format!(
                "sets sandbox.network.mode to {text}, which is wider than {}",
                effective.mode
            ),
            "remove sandbox.network.mode from this project file, or set it in ~/.servo/config.json",
        ));
    }

    if let Some(values) = network.get("allow") {
        let allow = parse_project_rules(values, source, "sandbox.network.allow")?;
        // Without a mode in either, the project's rules are what make it an allowlist.
        let is_allowlist = match &requested {
            Some((_, mode)) => *mode == NetworkMode::Allowlist,
            None => {
                effective.mode == NetworkMode::Allowlist
                    || effective.mode == NetworkMode::Open && !is_mode_stated
            }
        };
        if !is_allowlist {
            network.remove("allow");
        } else if effective.mode == NetworkMode::Allowlist || !effective.allow.is_empty() {
            for rule in &allow {
                if !effective
                    .allow
                    .iter()
                    .any(|allowed| rule_covered(rule, allowed))
                {
                    return Err(ConfigError::file(
                        source,
                        format!(
                            "sets sandbox.network.allow to {}, which is not inside the user allowlist",
                            rule_text(rule)
                        ),
                        "remove it, or add it to sandbox.network.allow in ~/.servo/config.json",
                    ));
                }
            }
        }
    }

    if let Some(values) = network.get("deny") {
        let deny = parse_project_rules(values, source, "sandbox.network.deny")?;
        let mut combined = effective.deny.clone();
        for rule in deny {
            if !combined.contains(&rule) {
                combined.push(rule);
            }
        }
        let combined = combined
            .iter()
            .map(|rule| Value::String(rule_text(rule)))
            .collect();
        network.insert("deny".to_owned(), Value::Array(combined));
    }
    // Without a mode of its own the merged block gets one from its rules, and the project's
    // replace the user's. So what is in effect is said.
    if requested.is_none() && effective.mode != NetworkMode::Open {
        let mode = Value::String(effective.mode.to_string());
        network.insert("mode".to_owned(), mode);
    }
    Ok(())
}

pub(super) fn parse_project_strings(
    values: &Value,
    source: &Path,
    path: &str,
) -> Result<Vec<String>, ConfigError> {
    let Some(values) = values.as_array() else {
        return Err(ConfigError::file(
            source,
            format!("{path} is not an array"),
            "write each entry as a string",
        ));
    };
    let mut strings = Vec::with_capacity(values.len());
    for value in values {
        let Some(text) = value.as_str() else {
            return Err(ConfigError::file(
                source,
                format!("{path} contains a non-string entry"),
                "write each entry as a string",
            ));
        };
        strings.push(text.to_owned());
    }
    Ok(strings)
}

pub(super) fn parse_project_rules(
    values: &Value,
    source: &Path,
    path: &str,
) -> Result<Vec<HostPort>, ConfigError> {
    let Some(values) = values.as_array() else {
        return Ok(Vec::new());
    };
    values
        .iter()
        .map(|value| {
            let text = value.as_str().unwrap_or_default();
            HostPort::parse(text).ok_or_else(|| {
                ConfigError::file(
                    source,
                    format!("{path} contains {text}, which is not a host or host:port rule"),
                    "write example.com, example.com:443, or *.example.com",
                )
            })
        })
        .collect()
}

pub(super) fn network_rank(mode: NetworkMode) -> u8 {
    match mode {
        NetworkMode::Off => 0,
        NetworkMode::Allowlist => 1,
        NetworkMode::Open => 2,
        _ => 0,
    }
}

pub(super) fn rule_covered(rule: &HostPort, allowed: &HostPort) -> bool {
    let port_covered = match allowed.port {
        None => true,
        Some(port) => rule.port == Some(port),
    };
    let host_covered = match allowed.host.strip_prefix("*.") {
        Some(user_suffix) => {
            let suffix = format!(".{user_suffix}");
            match rule.host.strip_prefix("*.") {
                Some(project_suffix) => {
                    project_suffix == user_suffix || project_suffix.ends_with(&suffix)
                }
                None => rule.host.ends_with(&suffix),
            }
        }
        None => rule.host == allowed.host,
    };
    port_covered && host_covered
}

pub(super) fn rule_text(rule: &HostPort) -> String {
    let host = if rule.host.contains(':') {
        format!("[{}]", rule.host)
    } else {
        rule.host.clone()
    };
    match rule.port {
        Some(port) => format!("{host}:{port}"),
        None => host,
    }
}
