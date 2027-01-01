use serde_json::json;

use super::*;

/// The keys are given out of order, because a build with `preserve_order` keeps them so.
#[test]
fn every_object_is_written_in_key_order() {
    let value = json!({ "z": [{ "b": 1, "a": 2 }], "a": { "d": null, "c": true } });
    assert_eq!(
        sorted(value).to_string(),
        r#"{"a":{"c":true,"d":null},"z":[{"a":2,"b":1}]}"#
    );
}
