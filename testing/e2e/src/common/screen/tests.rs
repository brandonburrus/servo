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
