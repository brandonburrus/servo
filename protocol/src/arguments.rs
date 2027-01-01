//! The JSON Schema of what a function in Rust takes, and reading it.

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

/// The schema of `T`, without what only names the Rust type.
#[must_use]
pub fn schema_of<T: JsonSchema>() -> Map<String, Value> {
    let schema = schemars::SchemaGenerator::default().into_root_schema_for::<T>();
    let mut schema = match schema.to_value() {
        Value::Object(schema) => schema,
        _ => Map::new(),
    };
    schema.remove("$schema");
    schema.remove("title");
    schema
}

/// The same for arguments, which can be none, as `()` is.
#[must_use]
pub fn input_of<Args: JsonSchema>() -> Map<String, Value> {
    let schema = schema_of::<Args>();
    match schema.get("type").and_then(Value::as_str) {
        Some("null") => Map::new(),
        _ => schema,
    }
}

/// Read `arguments` as what [`input_of`] describes.
///
/// # Errors
///
/// When they do not fit.
pub fn read<Args: DeserializeOwned>(arguments: Map<String, Value>) -> serde_json::Result<Args> {
    let is_empty = arguments.is_empty();
    serde_json::from_value(Value::Object(arguments)).or_else(|error| match is_empty {
        // `()` takes nothing, and is not written as an object.
        true => serde_json::from_value(Value::Null).map_err(|_| error),
        false => Err(error),
    })
}
