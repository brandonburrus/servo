use super::*;
use serde_json::json;

fn path(segments: &[&str]) -> Vec<String> {
    segments
        .iter()
        .map(|segment| (*segment).to_owned())
        .collect()
}

#[test]
fn a_dotted_key_splits_at_every_dot() {
    assert_eq!(
        parse("tui.bash_verbosity").unwrap(),
        path(&["tui", "bash_verbosity"])
    );
    assert_eq!(parse("model").unwrap(), path(&["model"]));
}

#[test]
fn a_quoted_segment_keeps_its_dots() {
    assert_eq!(
        parse(r#"providers.openai.models."gpt-4.1".context_window"#).unwrap(),
        path(&["providers", "openai", "models", "gpt-4.1", "context_window"])
    );
    assert_eq!(parse(r#""a\"b".c"#).unwrap(), path(&[r#"a"b"#, "c"]));
}

#[test]
fn a_bracketed_segment_keeps_its_dots_and_names_the_same_path() {
    let quoted = parse(r#"providers.openai.models."gpt-4.1".context_window"#).unwrap();
    assert_eq!(
        parse("providers.openai.models[gpt-4.1].context_window").unwrap(),
        quoted
    );
    assert_eq!(
        parse("providers.openai.models.[gpt-4.1].context_window").unwrap(),
        quoted
    );
    assert_eq!(parse("[a.b]").unwrap(), path(&["a.b"]));
    assert_eq!(parse("a[b][c]").unwrap(), path(&["a", "b", "c"]));
}

#[test]
fn a_malformed_key_is_refused_with_what_is_wrong() {
    for (text, problem) in [
        ("", "ends where a key segment should be"),
        ("a.", "ends where a key segment should be"),
        ("a..b", "empty key segment"),
        (".a", "empty key segment"),
        ("a[b", "does not close"),
        ("a[]", "empty `[]` segment"),
        (r#"a."b"#, "does not close"),
        (r#"a."""#, "empty quoted segment"),
        ("a b", "has ` b` after the key"),
        ("a]b", "has `]b` after the key"),
        ("a=b", "has `=b` after the key"),
    ] {
        let error = parse(text).unwrap_err();
        assert!(error.contains(problem), "{text:?}: {error}");
    }
}

#[test]
fn an_assignment_splits_at_the_first_equals_outside_a_segment() {
    assert_eq!(
        split_assignment("tui.bash_verbosity=output").unwrap(),
        (path(&["tui", "bash_verbosity"]), "output")
    );
    assert_eq!(split_assignment("a=b=c").unwrap(), (path(&["a"]), "b=c"));
    assert_eq!(
        split_assignment(r#"models."x=y".id=1"#).unwrap(),
        (path(&["models", "x=y", "id"]), "1")
    );
    assert_eq!(
        split_assignment("a[x=y]=").unwrap(),
        (path(&["a", "x=y"]), "")
    );
}

#[test]
fn an_assignment_without_a_value_is_refused() {
    assert!(split_assignment("a.b").unwrap_err().contains("no `=value`"));
    assert!(
        split_assignment("a b=c")
            .unwrap_err()
            .contains("after the key")
    );
    assert!(
        split_assignment("=c")
            .unwrap_err()
            .contains("empty key segment")
    );
}

#[test]
fn a_key_displays_quoted_only_where_a_segment_needs_it() {
    assert_eq!(
        display(&path(&["tui", "bash_verbosity"])),
        "tui.bash_verbosity"
    );
    assert_eq!(
        display(&path(&["providers", "o", "models", "gpt-4.1", "x"])),
        r#"providers.o.models."gpt-4.1".x"#
    );
    assert_eq!(display(&path(&["a b", r#"c"d"#])), r#""a b"."c\"d""#);
    for segments in [
        path(&["a", "b.c", "d"]),
        path(&["x=y"]),
        path(&["[odd]", "two words"]),
    ] {
        assert_eq!(parse(&display(&segments)).unwrap(), segments);
    }
}

#[test]
fn a_value_is_json_when_it_parses_and_text_otherwise() {
    assert_eq!(parse_value("output"), json!("output"));
    assert_eq!(parse_value("5000"), json!(5000));
    assert_eq!(parse_value("true"), json!(true));
    assert_eq!(parse_value(r#""true""#), json!("true"));
    assert_eq!(parse_value(r#"["A","B"]"#), json!(["A", "B"]));
    assert_eq!(parse_value(r#"{"auto": true}"#), json!({"auto": true}));
    assert_eq!(parse_value("openai/gpt-4.1"), json!("openai/gpt-4.1"));
    assert_eq!(parse_value(""), json!(""));
}
