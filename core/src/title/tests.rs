use super::*;

#[test]
fn a_name_is_trimmed() {
    assert_eq!(
        chosen_title("  fix the parser \n").as_deref(),
        Ok("fix the parser")
    );
}

#[test]
fn a_name_of_nothing_is_refused() {
    assert_eq!(chosen_title(""), Err(NameRefusal::Empty));
    assert_eq!(chosen_title(" \t\n "), Err(NameRefusal::Empty));
}

#[test]
fn a_name_with_a_control_character_inside_is_refused() {
    for name in [
        "two\nlines",
        "bell\u{7}",
        "esc\u{1b}[31m",
        "tab\there",
        "del\u{7f}",
    ] {
        assert_eq!(chosen_title(name), Err(NameRefusal::Control), "{name:?}");
    }
}

#[test]
fn a_name_of_exactly_the_limit_is_kept_whole() {
    let name = "x".repeat(TITLE_CHARS);
    assert_eq!(chosen_title(&name), Ok(name));
}

#[test]
fn a_longer_name_is_cut_with_an_ellipsis_at_the_limit() {
    let title = chosen_title(&"x".repeat(TITLE_CHARS + 1)).expect("a title");
    assert_eq!(title.chars().count(), TITLE_CHARS);
    assert!(title.ends_with('…'), "{title}");
}

#[test]
fn the_limit_counts_characters_not_bytes() {
    let name = "é".repeat(TITLE_CHARS);
    assert_eq!(chosen_title(&name).as_deref(), Ok(name.as_str()));
}

#[test]
fn a_refusal_says_what_to_change() {
    assert!(NameRefusal::Empty.to_string().contains("at least one"));
    assert!(NameRefusal::Control.to_string().contains("line break"));
}
