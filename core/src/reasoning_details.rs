//! Assembling `reasoning_details` from the fragments a reply streams them in.
//!
//! An endpoint that streams structured reasoning sends a few entries per chunk,
//! and a single thought arrives as many `reasoning.text` entries sharing an
//! `index`. Echoing those fragments back would send the endpoint a different
//! array than the one a whole reply carries, and a signed thought is only valid
//! as the endpoint wrote it. One function does the assembly so the streaming path
//! (the session folding deltas) and the whole-body path (the decoder) cannot
//! disagree on a byte.

use serde_json::Value;

const TEXT: &str = "reasoning.text";
const SUMMARY: &str = "reasoning.summary";

/// Append `fragment` to `into`, merging each entry into the one just before it
/// when they are the same thought continuing.
///
/// Consecutive `reasoning.text` entries of one `index` merge: the `text` is
/// concatenated and the last non-null `signature` wins, since a signature covers
/// the thought so far. `reasoning.summary` entries of one `index` merge by
/// concatenating `summary`. `reasoning.encrypted` entries are opaque and never
/// merged, and an entry that is not an object or has a type this does not know is
/// kept as it came. Only the immediately preceding entry is a candidate, so an
/// interleaved summary or encrypted entry keeps two thoughts apart.
pub(crate) fn append(into: &mut Vec<Value>, fragment: Vec<Value>) {
    for entry in fragment {
        match into.last_mut() {
            Some(last) if continues(last, &entry) => merge(last, &entry),
            _ => into.push(entry),
        }
    }
}

fn kind(entry: &Value) -> Option<&str> {
    entry.get("type")?.as_str()
}

/// Whether `entry` carries on the thought `last` ended with.
fn continues(last: &Value, entry: &Value) -> bool {
    let (Some(kind), Some(entry_kind)) = (kind(last), kind(entry)) else {
        return false;
    };
    (kind == TEXT || kind == SUMMARY)
        && kind == entry_kind
        && last.is_object()
        && last.get("index") == entry.get("index")
}

fn merge(last: &mut Value, entry: &Value) {
    let field = if kind(last) == Some(TEXT) {
        "text"
    } else {
        "summary"
    };
    let Some(last) = last.as_object_mut() else {
        return;
    };
    // Extended in place: copying the text so far for every fragment would cost
    // the square of its length, which an endpoint chooses.
    if let Some(more) = entry.get(field).and_then(Value::as_str) {
        match last.get_mut(field) {
            Some(Value::String(held)) => held.push_str(more),
            _ => {
                last.insert(field.to_owned(), Value::String(more.to_owned()));
            }
        }
    }
    if field == "text"
        && let Some(signature) = entry.get("signature").filter(|value| !value.is_null())
    {
        last.insert("signature".to_owned(), signature.clone());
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
    fn encrypted_entries_are_never_merged() {
        let sealed = json!({"type": "reasoning.encrypted", "data": "abc", "id": "r1", "format": "x", "index": 0});
        let merged = assembled(vec![vec![sealed.clone()], vec![sealed.clone()]]);
        assert_eq!(merged, vec![sealed.clone(), sealed]);
    }

    #[test]
    fn an_entry_between_two_texts_keeps_them_apart() {
        let summary = json!({"type": SUMMARY, "summary": "s", "index": 0});
        let merged = assembled(vec![vec![
            text("a", Value::Null, 0),
            summary.clone(),
            text("b", Value::Null, 0),
        ]]);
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
        let merged = assembled(vec![vec![
            text("a", Value::Null, 0),
            text("b", Value::Null, 1),
            summary.clone(),
        ]]);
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
        let merged = assembled(vec![vec![
            json!({"type": TEXT, "signature": "sig"}),
            json!({"type": TEXT, "text": "late", "signature": null}),
        ]]);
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
    fn pieces_and_the_whole_assemble_to_the_same_bytes() {
        let whole = vec![
            text("a", Value::Null, 0),
            text("b", json!("sig"), 0),
            json!({"type": SUMMARY, "summary": "x", "index": 0}),
            json!({"type": SUMMARY, "summary": "y", "index": 0}),
            json!({"type": "reasoning.encrypted", "data": "d", "index": 1}),
        ];
        let pieces = whole.iter().cloned().map(|entry| vec![entry]).collect();
        let streamed = assembled(pieces);
        let at_once = assembled(vec![whole]);
        assert_eq!(
            serde_json::to_vec(&streamed).unwrap(),
            serde_json::to_vec(&at_once).unwrap()
        );
        assert_eq!(streamed.len(), 3);
    }
}
