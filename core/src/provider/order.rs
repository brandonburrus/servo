//! Writing a request body in the order a tool was declared in.
//!
//! A model tends to write a call's arguments in the order its schema lists them, and
//! in the order its earlier calls have them. So the two keep their own order in the
//! bytes, while every other object is sorted to be the same on every build.

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{Error, ModelRequest, Result, WireRequest};

/// Where an API keeps the two things whose order a model follows.
pub(super) struct Places {
    /// The schema of each tool, in the order the request lists the tools.
    pub(super) schemas: fn(&mut Value) -> Vec<&mut Value>,
    /// The arguments of each earlier call, where the API takes them as an object.
    pub(super) arguments: fn(&mut Value) -> Vec<&mut Value>,
}

/// The bytes of `body`, sorted but for what `places` names.
pub(super) fn wire(
    mut body: Value,
    stream: bool,
    req: &ModelRequest,
    places: &Places,
) -> Result<WireRequest> {
    let kept: Vec<Value> = (places.arguments)(&mut body)
        .into_iter()
        .map(Value::take)
        .collect();
    body.sort_all_objects();
    for (place, arguments) in (places.arguments)(&mut body).into_iter().zip(kept) {
        *place = arguments;
    }
    for (schema, tool) in (places.schemas)(&mut body).into_iter().zip(&req.tools) {
        let declared = &tool.function.parameters;
        follow(schema, declared);
        order_required(schema, declared);
    }
    let body = serde_json::to_vec(&body)
        .map_err(|error| Error::Invalid(format!("the request body is not json: {error}")))?;
    Ok(WireRequest::new(body).with_stream(stream))
}

/// Give every object in `value` the key order it has in `declared`. A key that is
/// not declared goes last.
fn follow(value: &mut Value, declared: &Value) {
    match (value, declared) {
        (Value::Object(map), Value::Object(declared)) => {
            let mut rest = std::mem::take(map);
            for (key, declared) in declared {
                if let Some(mut value) = rest.shift_remove(key) {
                    follow(&mut value, declared);
                    map.insert(key.clone(), value);
                }
            }
            map.extend(rest);
        }
        (Value::Array(values), Value::Array(declared)) => {
            for (value, declared) in values.iter_mut().zip(declared) {
                follow(value, declared);
            }
        }
        _ => {}
    }
}

/// List the required parameters in the order they are declared in. Strict mode
/// requires them all, and lists them sorted.
fn order_required(schema: &mut Value, declared: &Value) {
    let Some(properties) = declared.get("properties").and_then(Value::as_object) else {
        return;
    };
    if let Some(required) = schema.get_mut("required").and_then(Value::as_array_mut) {
        required.sort_by_key(|name| {
            properties
                .keys()
                .position(|key| name == key)
                .unwrap_or(usize::MAX)
        });
    }
}

/// The objects in the list `body` has under `key`.
pub(super) fn each<'a>(
    body: &'a mut Value,
    key: &str,
) -> impl Iterator<Item = &'a mut Map<String, Value>> {
    body.get_mut(key)
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut)
}

#[cfg(test)]
mod tests;
