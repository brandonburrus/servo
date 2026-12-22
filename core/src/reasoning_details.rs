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
mod tests {
    use serde_json::json;

    use super::*;

    fn assembled(fragments: Vec<Vec<Value>>) -> Vec<Value> {
        let mut into = Vec::new();
        for fragment in fragments {
            append(&mut into, fragment);
        }
        into
    }

    fn text(text: &str, signature: Value, index: u32) -> Value {
        json!({"type": TEXT, "text": text, "signature": signature, "format": "unknown", "index": index})
    }

    #[test]
    fn text_entries_of_one_index_merge_and_the_last_signature_wins() {
        let merged = assembled(vec![
            vec![text("one ", Value::Null, 0)],
            vec![text("two ", json!("sig-a"), 0)],
            vec![text("three", Value::Null, 0)],
        ]);
        assert_eq!(merged, vec![text("one two three", json!("sig-a"), 0)]);
    }

    #[test]
    fn summary_entries_of_one_index_merge_by_their_summary() {
        let summary =
            |text: &str, index: u32| json!({"type": SUMMARY, "summary": text, "index": index});
        let merged = assembled(vec![
            vec![summary("short ", 0)],
            vec![summary("version", 0), summary("other", 1)],
        ]);
        assert_eq!(
            merged,
            vec![summary("short version", 0), summary("other", 1)]
        );
    }

    #[test]
    fn entries_that_arrive_together_are_kept_as_they_came() {
        let thought = |id: &str, text: &str| json!({"type": TEXT, "id": id, "text": text});
        let unindexed = vec![thought("r1", "one"), thought("r2", "two")];
        assert_eq!(assembled(vec![unindexed.clone()]), unindexed);
        // Alike in every way that lets a later delta continue an entry.
        let alike = vec![text("a", Value::Null, 0), text("b", json!("sig"), 0)];
        assert_eq!(assembled(vec![alike.clone()]), alike);
    }

    #[test]
    fn only_the_first_entry_of_a_delta_continues_what_earlier_deltas_left() {
        let merged = assembled(vec![
            vec![text("a", Value::Null, 0)],
            vec![text("b", Value::Null, 0), text("c", Value::Null, 0)],
        ]);
        assert_eq!(
            merged,
            vec![text("ab", Value::Null, 0), text("c", Value::Null, 0)]
        );
    }

    #[test]
    fn a_later_delta_continues_an_entry_only_when_the_ids_are_compatible() {
        let thought = |id: Value, text: &str| {
            let mut entry = json!({"type": TEXT, "text": text});
            if !id.is_null() {
                entry["id"] = id;
            }
            entry
        };
        let two = assembled(vec![
            vec![thought(json!("r1"), "one")],
            vec![thought(json!("r2"), "two")],
        ]);
        assert_eq!(
            two,
            vec![thought(json!("r1"), "one"), thought(json!("r2"), "two")]
        );
        for (first, second) in [
            (json!("r1"), json!("r1")),
            (json!("r1"), Value::Null),
            (Value::Null, json!("r1")),
        ] {
            let merged = assembled(vec![
                vec![thought(first, "one ")],
                vec![thought(second, "two")],
            ]);
            assert_eq!(merged, vec![thought(json!("r1"), "one two")]);
        }
        // A null id is a missing one, as some endpoints write it on every chunk.
        let merged = assembled(vec![
            vec![json!({"type": TEXT, "id": "r1", "text": "one "})],
            vec![json!({"type": TEXT, "id": null, "text": "two"})],
        ]);
        assert_eq!(merged, vec![thought(json!("r1"), "one two")]);
    }

    #[test]
    fn an_index_on_one_side_only_starts_a_new_entry() {
        let indexed = json!({"type": TEXT, "text": "a", "index": 0});
        let bare = json!({"type": TEXT, "text": "b"});
        for order in [[&indexed, &bare], [&bare, &indexed]] {
            let merged = assembled(order.iter().map(|entry| vec![(*entry).clone()]).collect());
            assert_eq!(merged, vec![order[0].clone(), order[1].clone()]);
        }
    }

    #[test]
    fn a_field_first_supplied_by_a_later_fragment_is_kept() {
        for (field, kind) in [("text", TEXT), ("summary", SUMMARY)] {
            let merged = assembled(vec![
                vec![json!({"type": kind, field: "a", "index": 0, "id": null})],
                vec![json!({"type": kind, field: "b", "index": 0, "id": "r1", "format": "x"})],
                vec![json!({"type": kind, field: "c", "index": 0, "format": "y", "later": null})],
            ]);
            assert_eq!(
                merged,
                vec![json!({"type": kind, field: "abc", "index": 0, "id": "r1", "format": "x"})]
            );
        }
    }

    #[test]
    fn encrypted_entries_are_never_merged() {
        let sealed = json!({"type": "reasoning.encrypted", "data": "abc", "id": "r1", "format": "x", "index": 0});
        let merged = assembled(vec![vec![sealed.clone()], vec![sealed.clone()]]);
        assert_eq!(merged, vec![sealed.clone(), sealed]);
    }

    #[test]
    fn an_entry_between_two_texts_keeps_them_apart() {
        let summary = json!({"type": SUMMARY, "summary": "s", "index": 0});
        let merged = assembled(vec![
            vec![text("a", Value::Null, 0)],
            vec![summary.clone()],
            vec![text("b", Value::Null, 0)],
        ]);
        assert_eq!(
            merged,
            vec![
                text("a", Value::Null, 0),
                summary,
                text("b", Value::Null, 0)
            ]
        );
    }

    #[test]
    fn text_of_another_index_or_kind_is_a_new_entry() {
        let summary = json!({"type": SUMMARY, "summary": "s", "index": 0});
        let merged = assembled(vec![
            vec![text("a", Value::Null, 0)],
            vec![text("b", Value::Null, 1)],
            vec![summary.clone()],
        ]);
        assert_eq!(
            merged,
            vec![
                text("a", Value::Null, 0),
                text("b", Value::Null, 1),
                summary
            ]
        );
    }

    #[test]
    fn a_missing_text_counts_as_nothing_and_a_missing_index_matches_a_missing_index() {
        let merged = assembled(vec![
            vec![json!({"type": TEXT, "signature": "sig"})],
            vec![json!({"type": TEXT, "text": "late", "signature": null})],
        ]);
        assert_eq!(
            merged,
            vec![json!({"type": TEXT, "text": "late", "signature": "sig"})]
        );
    }

    #[test]
    fn entries_this_does_not_understand_pass_through_unmerged() {
        let odd = vec![
            json!("bare"),
            json!({"no": "type"}),
            json!({"type": "reasoning.future", "index": 0}),
        ];
        let merged = assembled(vec![odd.clone(), odd.clone()]);
        assert_eq!(merged, [odd.clone(), odd].concat());
    }

    /// A thought streams as thousands of fragments, so copying the text held so
    /// far for each one would cost the square of its length.
    #[test]
    fn a_fragment_is_appended_into_the_text_already_held() {
        for (field, kind) in [("text", TEXT), ("summary", SUMMARY)] {
            let mut held = String::with_capacity(64);
            held.push_str("one ");
            let buffer = held.as_ptr();
            let mut first = json!({"type": kind, "index": 0});
            first[field] = Value::String(held);
            let mut into = vec![first];

            let mut more = json!({"type": kind, "index": 0});
            more[field] = json!("two");
            append(&mut into, vec![more]);

            let Value::String(joined) = &into[0][field] else {
                panic!("{field} is still text: {into:?}");
            };
            assert_eq!(joined, "one two");
            assert_eq!(joined.as_ptr(), buffer, "{field} was copied, not extended");
        }
    }

    #[test]
    fn a_fragment_replaces_a_field_that_held_no_text() {
        let merged = assembled(vec![
            vec![json!({"type": TEXT, "text": null, "index": 0})],
            vec![json!({"type": TEXT, "text": "late", "index": 0})],
            vec![json!({"type": TEXT, "text": 7, "index": 0})],
        ]);
        assert_eq!(
            merged,
            vec![json!({"type": TEXT, "text": "late", "index": 0})]
        );
    }

    #[test]
    fn pieces_assemble_to_the_bytes_of_the_whole_reply() {
        let whole = vec![
            text("ab", json!("sig"), 0),
            json!({"type": SUMMARY, "summary": "xy", "index": 0}),
            json!({"type": "reasoning.encrypted", "data": "d", "index": 1}),
        ];
        let pieces = [
            text("a", Value::Null, 0),
            text("b", json!("sig"), 0),
            json!({"type": SUMMARY, "summary": "x", "index": 0}),
            json!({"type": SUMMARY, "summary": "y", "index": 0}),
            json!({"type": "reasoning.encrypted", "data": "d", "index": 1}),
        ];
        let streamed = assembled(pieces.map(|entry| vec![entry]).to_vec());
        let at_once = assembled(vec![whole]);
        assert_eq!(
            serde_json::to_vec(&streamed).unwrap(),
            serde_json::to_vec(&at_once).unwrap()
        );
        assert_eq!(streamed.len(), 3);
    }
}
