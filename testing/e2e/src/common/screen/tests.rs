use super::Screen;

#[test]
fn text_drawn_once_and_moved_around_is_still_on_the_screen() {
    let mut screen = Screen::new(20, 3);
    screen.feed("\u{1b}[2J\u{1b}[1;1Hhello\u{1b}[2;1Hworld");
    screen.feed("\u{1b}[1;1H\u{1b}[Kbye");
    assert_eq!(screen.text(), "bye\nworld\n");
}

#[test]
fn a_wide_character_takes_two_cells() {
    let mut screen = Screen::new(6, 1);
    screen.feed("日\u{1b}[1;5Hx");
    assert_eq!(screen.text(), "日   x");
}

/// A write is a read from a pipe, so it can end anywhere.
#[test]
fn a_sequence_split_across_writes_still_positions_the_cursor() {
    let written = "\u{1b}[2J\u{1b}[1;1Hhello\u{1b}[2;1Hworld日";
    let mut expected = Screen::new(20, 3);
    expected.feed(written);
    for at in 0..=written.len() {
        if !written.is_char_boundary(at) {
            continue;
        }
        let mut screen = Screen::new(20, 3);
        screen.feed(&written[..at]);
        screen.feed(&written[at..]);
        assert_eq!(screen.text(), expected.text(), "split at {at}");
    }
}

#[test]
fn a_private_mode_is_not_a_position() {
    let mut screen = Screen::new(8, 1);
    screen.feed("\u{1b}[?1049habc");
    assert_eq!(screen.text(), "abc");
}

#[test]
fn a_link_draws_its_word_and_not_its_target_however_the_write_is_split() {
    let written = "\u{1b}]8;id=1;https://example.com\u{1b}\\a\u{1b}]8;;\u{7}b";
    for cut in (1..written.len()).filter(|cut| written.is_char_boundary(*cut)) {
        let mut screen = Screen::new(10, 1);
        screen.feed(&written[..cut]);
        screen.feed(&written[cut..]);
        assert_eq!(screen.text(), "ab", "cut at {cut}");
    }
}

#[test]
fn a_selected_row_is_the_reversed_one() {
    let mut screen = Screen::new(12, 2);
    screen.feed("\u{1b}[1;1H│ No\u{1b}[2;1H\u{1b}[38;5;7;7m│ Once\u{1b}[0m │");
    assert!(screen.selects("Once"));
    assert!(!screen.selects("No"));
    screen.feed("\u{1b}[2;1H\u{1b}[48;2;7;7;7m│ Once");
    assert!(
        !screen.selects("Once"),
        "parts of a color are no attributes"
    );
}
