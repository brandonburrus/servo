//! The strict-tool rewrite, frozen with the encoder versions that call it (v4
//! and v6, and v1 of the Responses encoder): changing it changes the bytes a stored request re-encodes to.

use std::collections::BTreeSet;

use serde_json::{Value, json};

/// Rewrite one serialized tool definition to the form a strict endpoint validates
/// arguments against: `strict` set, no properties beyond the declared ones, and
/// every property required.
///
/// Strict mode has no optional fields, so a property that was optional becomes
/// required but nullable ([`make_nullable`]), which is how the model still says
/// "not given". The rewrite is idempotent and runs on the serialized copy, so the
/// constant the model is documented against stays as it is. Only top-level
/// properties are rewritten; nested objects keep the schema their tool declared.
pub(in crate::provider) fn make_strict(tool: &mut Value) {
    let Some(function) = tool.get_mut("function").and_then(Value::as_object_mut) else {
        return;
    };
    function.insert("strict".to_owned(), Value::Bool(true));
    let Some(parameters) = function
        .get_mut("parameters")
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    let required: BTreeSet<String> = parameters
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|name| name.as_str().map(str::to_owned))
        .collect();
    // Sorted, so the order of `required` is the same on every run.
    let mut names = Vec::new();
    if let Some(properties) = parameters
        .get_mut("properties")
        .and_then(Value::as_object_mut)
    {
        properties.sort_keys();
        for (name, property) in properties {
            names.push(Value::String(name.clone()));
            if !required.contains(name) {
                make_nullable(property);
            }
        }
    }
    parameters.insert("required".to_owned(), Value::Array(names));
    parameters.insert("additionalProperties".to_owned(), Value::Bool(false));
}

/// Let `property` be `null`. A value has to satisfy every keyword that restricts
/// it, so each of `type`, `enum`, `anyOf`, and `oneOf` that is present is widened;
/// a schema with none of them already admits `null`.
fn make_nullable(property: &mut Value) {
    let Some(property) = property.as_object_mut() else {
        return;
    };
    match property.get_mut("type") {
        Some(Value::String(kind)) if kind != "null" => {
            let kind = std::mem::take(kind);
            property.insert("type".to_owned(), json!([kind, "null"]));
        }
        Some(Value::Array(kinds)) if !kinds.iter().any(|kind| kind == "null") => {
            kinds.push(json!("null"));
        }
        _ => {}
    }
    if let Some(Value::Array(values)) = property.get_mut("enum")
        && !values.contains(&Value::Null)
    {
        values.push(Value::Null);
    }
    for keyword in ["anyOf", "oneOf"] {
        if let Some(Value::Array(branches)) = property.get_mut(keyword)
            && !branches.iter().any(admits_null)
        {
            branches.push(json!({"type": "null"}));
        }
    }
}

/// Whether a branch already matches `null` by its `type` or `enum`. A second
/// matching branch would break `oneOf`.
fn admits_null(schema: &Value) -> bool {
    let listed = |keyword: &str| schema.get(keyword).and_then(Value::as_array);
    schema.get("type").is_some_and(|kind| kind == "null")
        || listed("type").is_some_and(|kinds| kinds.iter().any(|kind| kind == "null"))
        || listed("enum").is_some_and(|values| values.contains(&Value::Null))
}
