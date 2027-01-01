//! The JSON Schema of `config.json` and `.servo.json`, written from the key tree and
//! from what each plugin says of its own block.
//!
//! A file is one layer of the configuration, so the schema is looser than the loader
//! on purpose: it catches a misspelled key, a wrong type, and a misspelled token, and
//! leaves what only the merged configuration can answer to Servo.

use std::sync::Arc;

use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::Plugin;
use servo_agent_plugin_sdk::json::sorted;

use super::super::rows::{ENTRIES, LONGEST_RUN, SLOWEST};
use super::super::{MIN_MAX_WIDTH, SCHEMA_URL};
use super::{
    CORE_ROOTS, Default, Entry, Form, LEGACY_ROOTS, Node, PLUGIN, ROOTS, Scope, WRAPPER_ROOTS,
};

/// The JSON Schema of `config.json` and `.servo.json` for a build with `plugins`
/// installed, the one published at `https://getservo.dev/config.json`.
///
/// Core's keys come from the key tree, and each plugin's block from its
/// [`Plugin::config_schema`].
#[must_use]
pub fn config_json_schema(plugins: &[Arc<dyn Plugin>]) -> Value {
    let mut properties = Map::new();
    for entry in ROOTS {
        properties.insert(entry.name.to_owned(), entry_schema(entry));
    }
    // A key that moved or went is refused wherever it is written.
    for root in LEGACY_ROOTS.iter().chain(WRAPPER_ROOTS) {
        properties.insert((*root).to_owned(), Value::Bool(false));
    }
    for plugin in plugins {
        let manifest = plugin.manifest();
        // `tui` and `sandbox` are blocks core shares with the plugin of that name,
        // and the key tree has all of each.
        if !CORE_ROOTS.contains(&&*manifest.id) {
            let block = block_schema(&manifest.description, plugin.config_schema());
            properties.insert(manifest.id.into_owned(), block);
        }
    }
    let mut schema = json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "$id": SCHEMA_URL,
        "title": "Servo configuration",
        "description": "config.json and .servo.json. Each file is one layer, so a key another \
             layer may give is not required here. Servo refuses a user-only key in .servo.json.",
        "type": "object",
        // The files are JSONC, which VS Code would otherwise report in a `.json` file.
        "allowComments": true,
        "allowTrailingCommas": true,
        "properties": properties,
        // A plugin this build does not ship.
        "additionalProperties": block_schema("The block of the plugin with this id.", None),
    });
    super::super::experimental::leave_out_unreleased(&mut schema);
    sorted(schema)
}

/// A plugin's block: the keys the host owns, beside the plugin's own.
fn block_schema(description: &str, own: Option<Value>) -> Value {
    let mut block = match own {
        Some(Value::Object(block)) => block,
        _ => Map::from_iter([("type".to_owned(), json!("object"))]),
    };
    // What a generator writes for a document of its own.
    block.remove("$schema");
    block.remove("title");
    block.insert("description".to_owned(), description.into());
    let properties = block.entry("properties").or_insert_with(|| json!({}));
    if let (Some(properties), Node::OpenObject(host)) = (properties.as_object_mut(), &PLUGIN.node) {
        for entry in *host {
            properties.insert(entry.name.to_owned(), entry_schema(entry));
        }
    }
    Value::Object(block)
}

fn entry_schema(entry: &Entry) -> Value {
    let mut schema = node_schema(&entry.node);
    let mut description = plain(entry.doc.text);
    match entry.doc.default {
        Default::Json(value) => {
            schema["default"] = serde_json::from_str(value).expect("a default that is JSON");
        }
        Default::Text(text) => {
            // The list the reference page prints under its table is not here.
            let text = plain(text).replace(" (below)", "");
            description = format!("{description} Default: {text}.");
        }
        Default::Required | Default::None => {}
    }
    schema["description"] = description.into();
    schema
}

fn node_schema(node: &Node) -> Value {
    match node {
        Node::String => json!({ "type": "string" }),
        Node::OneOf(values) => json!({ "type": "string", "enum": values }),
        Node::OneOfOrTime(values) => json!({
            "type": "string",
            "pattern": format!("^({}|0*[1-9][0-9]*[smh])$", values.join("|")),
        }),
        Node::Integer => json!({ "type": "integer", "minimum": 0 }),
        Node::Number => json!({ "type": "number", "minimum": 0 }),
        Node::Bool => json!({ "type": "boolean" }),
        Node::Integers => json!({ "type": "array", "items": { "type": "integer", "minimum": 0 } }),
        Node::Strings => json!({ "type": "array", "items": { "type": "string" } }),
        Node::StringsOf(values) => {
            json!({ "type": "array", "items": { "type": "string", "enum": values } })
        }
        Node::Any(form) => form_schema(*form),
        Node::OneOfOrObject(values, fields) => json!({
            "anyOf": [node_schema(&Node::OneOf(values)), closed_object_schema(fields)]
        }),
        Node::Object(fields) => closed_object_schema(fields),
        Node::OpenObject(fields) => object_schema(fields),
        Node::Map(inner) => {
            json!({ "type": "object", "additionalProperties": node_schema(inner) })
        }
    }
}

/// An object that takes these keys and no other.
fn closed_object_schema(fields: &[Entry]) -> Value {
    let mut object = object_schema(fields);
    object["additionalProperties"] = false.into();
    object
}

fn object_schema(fields: &[Entry]) -> Value {
    let properties: Map<String, Value> = fields
        .iter()
        .map(|field| (field.name.to_owned(), entry_schema(field)))
        .collect();
    let mut object = json!({ "type": "object", "properties": properties });
    // Only a key that user config alone may set has to be in the block: a project
    // layer may give any other.
    let required: Vec<&str> = fields
        .iter()
        .filter(|field| field.scope == Scope::UserOnly)
        .filter(|field| matches!(field.doc.default, Default::Required))
        .map(|field| field.name)
        .collect();
    if !required.is_empty() {
        object["required"] = required.into();
    }
    object
}

fn form_schema(form: Form) -> Value {
    match form {
        Form::Grant => {
            let named = |key: &str| {
                json!({
                    "type": "object",
                    "properties": { key: { "type": "string" } },
                    "required": [key],
                    "additionalProperties": false,
                })
            };
            json!({ "anyOf": [{ "type": "string" }, named("secret"), named("env")] })
        }
        Form::Token(values) => json!({ "type": "string", "enum": values }),
        Form::SignedInteger => json!({ "type": "integer" }),
        Form::Width => json!({
            "anyOf": [{ "type": "integer", "minimum": MIN_MAX_WIDTH }, { "type": "string", "enum": ["full"] }]
        }),
        Form::Theme => json!({
            "anyOf": [
                { "type": "string" },
                {
                    "type": "object",
                    "properties": { "dark": { "type": "string" }, "light": { "type": "string" } },
                    "additionalProperties": false
                }
            ]
        }),
        Form::RowEntries => json!({
            "type": "array",
            "maxItems": ENTRIES,
            "items": {
                "anyOf": [
                    { "type": "string" },
                    {
                        "type": "object",
                        "properties": {
                            "command": { "type": "string" },
                            "args": { "type": "array", "items": { "type": "string" } },
                            "refresh_s": { "type": "integer", "minimum": 1, "maximum": SLOWEST },
                            "every_s": { "type": "integer", "minimum": 1, "maximum": SLOWEST },
                            "timeout_s": { "type": "integer", "minimum": 1, "maximum": LONGEST_RUN },
                        },
                        "required": ["command"],
                        "additionalProperties": false,
                    },
                ],
            },
        }),
        Form::ResponseFormat => json!({
            "anyOf": [
                { "type": "string", "enum": ["text", "json_object"] },
                {
                    "type": "object",
                    "properties": {
                        "json_schema": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string", "minLength": 1 },
                                "schema": { "type": "object" },
                                "strict": { "type": "boolean" },
                            },
                            "required": ["name", "schema"],
                            "additionalProperties": false,
                        },
                    },
                    "required": ["json_schema"],
                    "additionalProperties": false,
                },
            ],
        }),
    }
}

/// A description as an editor's hover shows it: a markdown link keeps its text, since
/// a path into the docs site leads nowhere from a config file.
fn plain(text: &str) -> String {
    let mut plain = String::new();
    let mut rest = text;
    while let Some(middle) = rest.find("](") {
        let (Some(open), Some(close)) = (rest[..middle].rfind('['), rest[middle..].find(')'))
        else {
            break;
        };
        plain.push_str(&rest[..open]);
        plain.push_str(&rest[open + 1..middle]);
        rest = &rest[middle + close + 1..];
    }
    plain.push_str(rest);
    plain
}

#[cfg(test)]
mod tests;
