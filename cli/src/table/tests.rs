use super::*;

#[test]
fn a_row_with_no_last_cell_ends_at_its_last_column() {
    let text = render(
        vec!["A".to_owned(), "B".to_owned()],
        vec![vec!["long".to_owned(), String::new()]],
    );
    assert_eq!(text, "A     B\nlong\n");
}

#[test]
fn a_control_character_is_escaped_before_the_widths_are_taken() {
    let text = render(
        vec!["A".to_owned(), "B".to_owned()],
        vec![
            vec!["\u{9b}".to_owned(), "x".to_owned()],
            vec!["xxxxxx".to_owned(), "y".to_owned()],
        ],
    );
    assert_eq!(text, "A       B\n\\u{9b}  x\nxxxxxx  y\n");
}

/// A bidirectional override is not a control character, and it reorders what
/// the terminal draws all the same.
#[test]
fn a_bidi_control_is_spelled_before_the_widths_are_taken() {
    let text = render(
        vec!["A".to_owned(), "B".to_owned()],
        vec![
            vec!["\u{202e}".to_owned(), "x".to_owned()],
            vec!["xxxxxxxxx".to_owned(), "y".to_owned()],
        ],
    );
    assert_eq!(text, "A          B\n\\u{202e}   x\nxxxxxxxxx  y\n");
}

#[test]
fn prose_keeps_its_line_breaks_and_spells_bidi_controls() {
    assert_eq!(
        printable_lines("é\u{2066}b\nc\u{2069}"),
        "é\\u{2066}b\nc\\u{2069}"
    );
}

#[test]
fn json_spells_a_bidi_control_without_changing_the_value() {
    let value = "é a\u{202e}b\u{2069}";
    let line = serde_json::to_string(value).expect("a string serializes");

    let printed = printable_json(line);

    assert_eq!(printed, "\"é a\\u202eb\\u2069\"");
    assert_eq!(
        serde_json::from_str::<String>(&printed).expect("still JSON"),
        value
    );
}

/// The line breaks of pretty-printed JSON are its layout, not a value.
#[test]
fn json_with_nothing_to_spell_is_left_as_it_is() {
    let pretty = "{\n  \"a\": 1\n}".to_owned();
    assert_eq!(printable_json(pretty.clone()), pretty);
}

/// JSON takes DEL and the C1 controls as they are inside a string, and a terminal may
/// act on them.
#[test]
fn json_spells_the_controls_it_would_leave_in_a_string() {
    let line = "{\r\n\t\"a\": \"\u{7f}\u{9b}31m\"}".to_owned();
    let printed = printable_json(line.clone());
    assert_eq!(printed, "{\r\n\t\"a\": \"\\u007f\\u009b31m\"}");
    let value = |text: &str| serde_json::from_str::<serde_json::Value>(text).expect("JSON");
    assert_eq!(value(&printed), value(&line));
}
