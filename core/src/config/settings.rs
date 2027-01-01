//! Every setting a person can change, for a surface that lists them.
//!
//! What there is to set, what it does, and its default are read from the schema an editor
//! checks the file against ([`config_json_schema`](super::config_json_schema)), which has
//! the settings of the plugins too, so the two cannot say different things.

use serde_json::Value;
use servo_agent_plugin_sdk::{ConfigOverridden, ConfigSetting, ConfigSettingKind};

use super::{ResolvedSetting, UserConfig, applies, keys, resolved_value};

/// The settings of `schema`, sorted by key, with what `user` sets and what wins over it.
///
/// `in_force` is what every layer together comes to.
#[must_use]
pub fn settings(
    schema: &Value,
    user: &UserConfig,
    in_force: &[ResolvedSetting],
) -> Vec<ConfigSetting> {
    let mut found = Vec::new();
    walk(schema, &mut Vec::new(), &mut |path, node| {
        let set = user.get(path).cloned();
        if set.is_none() && is_elsewhere(path) {
            return;
        }
        let about = node["description"].as_str().unwrap_or_default();
        found.push(
            ConfigSetting::new(keys::display(path), about, kind(node), applies(path))
                .with_default(node.get("default").cloned())
                .with_set(set)
                .with_overridden(overridden(path, user, in_force)),
        );
    });
    found.sort_by(|one, other| one.key.cmp(&other.key));
    found
}

/// Whether the setting is no use in a list: the line for editors, a block that nothing
/// reads, and the switch of a plugin, which has a list of its own.
fn is_elsewhere(path: &[String]) -> bool {
    match path {
        [root] => root == "$schema" || root == "experimental",
        [_, key] => key == "disabled",
        _ => false,
    }
}

/// Give `each` every setting under `node`. A block of named settings is not one itself, and
/// a map is, because only the person knows its names.
fn walk(node: &Value, path: &mut Vec<String>, each: &mut impl FnMut(&[String], &Value)) {
    let fields = node["properties"].as_object();
    let Some(fields) = fields.filter(|fields| !fields.is_empty()) else {
        // A key that is refused wherever it is written has `false` for a schema.
        if node.is_object() && !path.is_empty() {
            each(path, node);
        }
        return;
    };
    for (name, field) in fields {
        path.push(name.clone());
        walk(field, path, each);
        path.pop();
    }
}

fn kind(node: &Value) -> ConfigSettingKind {
    let choices = choices(node);
    if !choices.is_empty() {
        return ConfigSettingKind::Choice(choices);
    }
    // One that may also be `null` names both types.
    let types = match &node["type"] {
        Value::Array(types) => types.iter().filter_map(Value::as_str).collect(),
        Value::String(one) => vec![one.as_str()],
        _ => Vec::new(),
    };
    match types.into_iter().find(|name| *name != "null") {
        Some("boolean") => ConfigSettingKind::Switch,
        Some("integer" | "number") => ConfigSettingKind::Number,
        Some("string") => ConfigSettingKind::Text,
        _ => ConfigSettingKind::Json,
    }
}

/// The words a setting takes, when it takes no others. A plugin that says something of each
/// writes them one by one.
fn choices(node: &Value) -> Vec<String> {
    let words = |list: &Value| -> Vec<String> {
        let words = list.as_array().into_iter().flatten();
        words.filter_map(Value::as_str).map(str::to_owned).collect()
    };
    if node["enum"].is_array() {
        return words(&node["enum"]);
    }
    let Some(forms) = node["oneOf"].as_array() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for form in forms {
        match (form["const"].as_str(), form["enum"].is_array()) {
            (Some(word), _) => found.push(word.to_owned()),
            (None, true) => found.extend(words(&form["enum"])),
            (None, false) => return Vec::new(),
        }
    }
    found
}

fn overridden(
    path: &[String],
    user: &UserConfig,
    in_force: &[ResolvedSetting],
) -> Option<ConfigOverridden> {
    let user = user.path.display().to_string();
    let wins = in_force
        .iter()
        .filter(|setting| !setting.waits_for_trust && setting.key.starts_with(path))
        .find(|setting| setting.source != user)?;
    Some(ConfigOverridden::new(
        resolved_value(in_force, path)?,
        wins.source.clone(),
    ))
}

#[cfg(test)]
mod tests;
