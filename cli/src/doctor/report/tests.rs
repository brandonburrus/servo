use super::*;
use serde_json::json;

#[test]
fn overall_status_follows_fail_then_warn_then_pass() {
    let pass = check("a", Status::Pass, "ok", None, json!({}));
    let skip = check("b", Status::Skip, "n/a", None, json!({}));
    let warn = check("c", Status::Warn, "hmm", Some("fix it"), json!({}));
    let fail = check("d", Status::Fail, "no", Some("fix it"), json!({}));
    assert_eq!(
        DoctorReport::new("v".into(), vec![pass.clone()]).status,
        Status::Pass
    );
    assert_eq!(
        DoctorReport::new("v".into(), vec![pass.clone(), skip]).status,
        Status::Pass
    );
    assert_eq!(
        DoctorReport::new("v".into(), vec![pass.clone(), warn.clone()]).status,
        Status::Warn
    );
    let report = DoctorReport::new("v".into(), vec![pass, warn, fail]);
    assert_eq!(report.status, Status::Fail);
    assert_eq!(report.exit_code(), 1);
    assert_eq!(DoctorReport::new("v".into(), Vec::new()).exit_code(), 0);
}

#[test]
fn control_characters_are_replaced_or_dropped() {
    let clean = sanitize_controls("a\nb\rc\td\x1b[31m\u{202e}f\u{2028}g");
    assert_eq!(clean, "a b c d[31mf g");
    let message = check(
        "x",
        Status::Fail,
        "bad\nline\x1b[31m".repeat(100),
        Some("hint\twith\rcontrols"),
        json!({}),
    );
    assert!(!message.summary.contains('\n'));
    assert!(!message.summary.contains('\x1b'));
    assert!(message.summary.len() <= MESSAGE_LIMIT);
    assert_eq!(message.hint.as_deref(), Some("hint with controls"));
}

#[test]
fn messages_and_data_strings_are_byte_bounded_at_char_boundaries() {
    let long = "é".repeat(1000);
    let message = clean_message(&long);
    assert!(message.len() <= MESSAGE_LIMIT);
    assert!(message.ends_with("..."));
    let built = check("x", Status::Pass, "ok", None, json!({ "text": long }));
    let text = built.data["text"].as_str().unwrap();
    assert!(text.len() <= DATA_STRING_LIMIT);
    assert!(text.ends_with("..."));
}

#[test]
fn collections_are_capped_with_an_omitted_count() {
    let items: Vec<Value> = (0..20).map(Value::from).collect();
    let built = check("x", Status::Pass, "ok", None, json!({ "items": items }));
    assert_eq!(
        built.data["items"].as_array().unwrap().len(),
        COLLECTION_LIMIT
    );
    assert_eq!(built.data["items_omitted"], 4);
}

#[test]
fn deep_data_is_capped() {
    let mut value = json!("leaf");
    for _ in 0..12 {
        value = json!({ "deeper": value });
    }
    let built = check("x", Status::Pass, "ok", None, value);
    let rendered = serde_json::to_string(&built.data).unwrap();
    assert!(rendered.contains("nested data omitted"));
}
