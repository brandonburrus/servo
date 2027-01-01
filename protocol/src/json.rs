//! JSON written the same way on every build.
//!
//! A `serde_json` object keeps its keys in the order they were put in, because this
//! crate turns on its `preserve_order` feature. The order tells nothing apart, so bytes
//! that are hashed, compared, or cached by a provider are sorted here. The exceptions
//! are a tool's parameters and a call's arguments, whose order a model follows.

use serde::{Serialize as _, Serializer};
use serde_json::{Map, Value};

/// `value` with the keys of every object in it sorted.
#[must_use]
pub fn sorted(mut value: Value) -> Value {
    value.sort_all_objects();
    value
}

/// Write `map` with the keys of every object in it sorted, as a `serialize_with`.
///
/// # Errors
///
/// Those of `serializer`.
pub fn serialize_sorted<S: Serializer>(
    map: &Map<String, Value>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    sorted(Value::Object(map.clone())).serialize(serializer)
}

#[cfg(test)]
mod tests;
