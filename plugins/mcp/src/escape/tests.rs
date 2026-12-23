use super::*;

#[test]
fn clean_text_is_borrowed_and_keeps_newline_and_tab() {
    let clean = "plain text\nindented\tline";
    assert!(matches!(escape(clean), Cow::Borrowed(_)));
    assert_eq!(escape(clean), clean);
}

#[test]
fn controls_and_bidi_are_spelled_visibly() {
    assert_eq!(
        escape("a\u{1b}[31m\u{7}\u{9b}b\u{202e}c\u{2066}d"),
        "a\\u{1b}[31m\\u{7}\\u{9b}b\\u{202e}c\\u{2066}d"
    );
}

#[test]
fn json_text_stays_valid_while_spelling_controls_and_bidi() {
    let clean = r#"{"text":"line\nword"}"#;
    assert!(matches!(escape_json(clean), Cow::Borrowed(_)));
    let hostile = "{\"text\":\"a\u{1b}\u{85}b\u{202e}c\u{7f}\"}";
    let safe = escape_json(hostile);
    assert_eq!(safe, r#"{"text":"a\u001b\u0085b\u202ec\u007f"}"#);
    let parsed: serde_json::Value = serde_json::from_str(&safe).expect("still JSON");
    assert_eq!(parsed["text"], "a\u{1b}\u{85}b\u{202e}c\u{7f}");
}

#[test]
fn a_line_folds_whitespace_before_escaping() {
    assert_eq!(
        escape_line("  one\n\ttwo\u{1b}[31m  \u{202e}three "),
        "one two\\u{1b}[31m \\u{202e}three"
    );
}
