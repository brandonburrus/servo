use serde_json::{Value, json};

use super::*;

fn said(texts: &[&str]) -> Vec<Message> {
    let user =
        |text: &&str| json!({ "role": "user", "content": [{ "type": "text", "text": text }] });
    let list = texts.iter().map(user).collect::<Vec<_>>();
    serde_json::from_value(Value::Array(list)).expect("messages")
}

fn read(bytes: &[u8], logged: &[Message]) -> Result<Vec<Message>, String> {
    from_bytes(bytes, || Ok(logged.to_vec()), |reason| reason)
}

/// `(at, removed, added)` of each change, once the blob is known to give `sent` back.
fn stored(logged: &[&str], sent: &[&str]) -> Vec<(usize, usize, usize)> {
    let (logged, sent) = (said(logged), said(sent));
    let bytes = to_bytes(&logged, &sent).expect("serializes");
    assert_eq!(read(&bytes, &logged).expect("reads"), sent);
    let changes = changes(&logged, &sent);
    let places = changes.iter();
    places
        .map(|change| (change.at, change.removed, change.messages.len()))
        .collect()
}

#[test]
fn only_what_differs_is_stored() {
    let logged = ["a", "b", "c", "d", "e"];
    assert_eq!(stored(&logged, &logged), []);
    assert_eq!(
        stored(&logged, &["a", "B", "c", "D", "e"]),
        [(1, 1, 1), (3, 1, 1)]
    );
    assert_eq!(
        stored(&logged, &["x", "a", "b", "c", "D", "e"]),
        [(0, 0, 1), (3, 1, 1)]
    );
    assert_eq!(
        stored(&logged, &["a", "b", "c", "d", "e", "x"]),
        [(5, 0, 1)]
    );
    assert_eq!(stored(&logged, &["a", "c", "e"]), [(1, 1, 0), (3, 1, 0)]);
    assert_eq!(stored(&logged, &["d", "e"]), [(0, 3, 0)]);
    assert_eq!(stored(&logged, &[]), [(0, 5, 0)]);
    assert_eq!(stored(&[], &["a"]), [(0, 0, 1)]);
    assert_eq!(stored(&["a", "a", "a"], &["a", "a"]), [(0, 1, 0)]);
}

#[test]
fn two_long_lists_with_nothing_in_common_are_one_change() {
    let texts = |start: usize| {
        (start..start + 1000)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
    };
    let (logged, sent) = (texts(0), texts(5000));
    let logged: Vec<&str> = logged.iter().map(String::as_str).collect();
    let sent: Vec<&str> = sent.iter().map(String::as_str).collect();
    assert_eq!(stored(&logged, &sent), [(0, 1000, 1000)]);
}

/// Or a secret that was learned late would be a new blob with each request.
#[test]
fn the_same_change_in_a_longer_conversation_is_the_same_blob() {
    let short = to_bytes(&said(&["a", "key", "c"]), &said(&["a", "***", "c"])).unwrap();
    let long = to_bytes(
        &said(&["a", "key", "c", "d"]),
        &said(&["a", "***", "c", "d"]),
    )
    .unwrap();
    assert_eq!(short, long);
}

#[test]
fn a_blob_with_the_whole_list_is_still_read_without_the_log() {
    let sent = said(&["a", "b"]);
    let bytes = serde_json::to_vec(&sent).unwrap();
    let read = from_bytes(
        &bytes,
        || Err("asked for the log".to_owned()),
        |reason| reason,
    );
    assert_eq!(read.expect("reads"), sent);
}

#[test]
fn changes_that_do_not_fit_the_log_are_refused() {
    let logged = said(&["a", "b"]);
    let change =
        |at: usize, removed: usize| json!({ "at": at, "removed": removed, "messages": [] });
    for changes in [
        json!([change(3, 0)]),
        json!([change(1, 2)]),
        json!([change(1, usize::MAX)]),
        json!([change(1, 1), change(0, 1)]),
    ] {
        let bytes = json!({ "changes": changes }).to_string();
        let refused = read(bytes.as_bytes(), &logged).expect_err(&bytes);
        assert!(refused.contains("do not fit"), "{refused}");
    }
    for bytes in ["{}", "", "{\"changes\":[],\"more\":1}"] {
        let refused = read(bytes.as_bytes(), &logged).expect_err(bytes);
        assert!(refused.contains("not the recorded list"), "{refused}");
    }
}
