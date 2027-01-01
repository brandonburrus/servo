//! The JSON Schema of a plugin's settings, made from the type that reads them.

use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde_json::Value;

/// The JSON Schema of `T`, the type that reads a plugin's settings, as
/// [`Plugin::config_schema`](crate::Plugin::config_schema) returns it.
///
/// Draft-07 with every subschema inline, so the result can sit inside a larger
/// document. A doc comment's line breaks are joined, and a `null` default is
/// dropped: a value read as raw JSON states one even where `null` is not accepted.
#[must_use]
pub fn settings_schema<T: JsonSchema>() -> Value {
    let mut schema = SchemaSettings::draft07()
        .with(|settings| settings.inline_subschemas = true)
        .into_generator()
        .into_root_schema_for::<T>()
        .to_value();
    tidy(&mut schema);
    schema
}

fn tidy(schema: &mut Value) {
    match schema {
        Value::Object(map) => {
            // A property may itself be named `default` or `description`; its value
            // is then a schema object, which neither arm below matches.
            if map.get("default").is_some_and(Value::is_null) {
                map.remove("default");
            }
            if let Some(Value::String(text)) = map.get_mut("description") {
                *text = paragraphs(text);
            }
            map.values_mut().for_each(tidy);
        }
        Value::Array(items) => items.iter_mut().for_each(tidy),
        _ => {}
    }
}

/// `text` with each paragraph on one line.
fn paragraphs(text: &str) -> String {
    text.split("\n\n")
        .map(|paragraph| paragraph.replace('\n', " "))
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests;
