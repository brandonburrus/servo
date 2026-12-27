//! JSON written the same way on every build.
//!
//! A `serde_json` object keeps its keys sorted unless some crate in the build turns on
//! its `preserve_order` feature, and then it keeps the order they were put in. Cargo
//! gives one answer to the whole program, and a dependency chooses it. Bytes that are
//! hashed, compared, or cached by a provider are sorted here instead.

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
