//! Assembling `reasoning_details` from the fragments a reply streams them in.
//!
//! An endpoint that streams structured reasoning sends a few entries per chunk,
//! and a single thought arrives as many `reasoning.text` entries sharing an
//! `index`. Echoing those fragments back would send the endpoint a different
//! array than the one a whole reply carries, and a signed thought is only valid
//! as the endpoint wrote it. So a later delta's fragment is joined to the entry
//! it continues, and entries that arrive together, a whole body's among them,
//! are kept exactly as the endpoint sent them.

use serde_json::Value;

const TEXT: &str = "reasoning.text";
const SUMMARY: &str = "reasoning.summary";

/// Append the entries of one delta to what earlier deltas left in `into`.
///
/// Only the delta's first entry can continue anything, and only the last entry
/// held: two that arrive together are two, whatever they share. It continues a
/// `reasoning.text` or `reasoning.summary` entry of the same type when both
/// name the same `index` or neither names one, and their `id`s do not differ.
/// `reasoning.encrypted` entries are opaque and never merged, and an entry that
/// is not an object or has a type this does not know is kept as it came.
pub(crate) fn append(into: &mut Vec<Value>, fragment: Vec<Value>) {
    let mut entries = fragment.into_iter();
    if let Some(first) = entries.next() {
        match into.last_mut() {
            Some(last) if continues(last, &first) => merge(last, first),
            _ => into.push(first),
        }
    }
    into.extend(entries);
}

fn kind(entry: &Value) -> Option<&str> {
    entry.get("type")?.as_str()
}

/// A field that says something: `null` is how some endpoints write one they have
/// nothing for.
fn given<'a>(entry: &'a Value, field: &str) -> Option<&'a Value> {
    entry.get(field).filter(|value| !value.is_null())
}

/// Whether `entry` carries on the thought `last` ended with.
fn continues(last: &Value, entry: &Value) -> bool {
    let (Some(kind), Some(entry_kind)) = (kind(last), kind(entry)) else {
        return false;
    };
    (kind == TEXT || kind == SUMMARY)
        && kind == entry_kind
        && given(last, "index") == given(entry, "index")
        && match (given(last, "id"), given(entry, "id")) {
            (Some(held), Some(id)) => held == id,
            _ => true,
        }
}

/// Fold `entry` into `last`: the thought's text grows, the newest signature
/// wins, and any other field is kept from the first fragment that gives it.
fn merge(last: &mut Value, entry: Value) {
    let field = if kind(last) == Some(TEXT) {
        "text"
    } else {
        "summary"
    };
    let (Value::Object(last), Value::Object(entry)) = (last, entry) else {
        return;
    };
    for (key, value) in entry {
        if value.is_null() {
            continue;
        }
        match last.get_mut(&key) {
            // Extended in place: copying the text so far for every fragment
            // would cost the square of its length, which an endpoint chooses.
            Some(Value::String(held)) if key == field => {
                held.push_str(value.as_str().unwrap_or_default());
            }
            None | Some(Value::Null) => {
                last.insert(key, value);
            }
            // A signature covers the thought so far, and text replaces a
            // field that held none.
            Some(held) if key == "signature" || (key == field && value.is_string()) => {
                *held = value;
            }
            Some(_) => {}
        }
    }
}

#[cfg(test)]
mod tests;
