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
