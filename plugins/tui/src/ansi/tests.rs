use super::Painter;
use ratatui::style::{Color, Modifier, Style};

fn base() -> Style {
    Style::new()
        .fg(Color::Indexed(8))
        .add_modifier(Modifier::DIM)
}

fn text(painted: &[(char, Style)]) -> String {
    painted.iter().map(|(c, _)| *c).collect()
}

/// The foreground of the first character `line` paints over `page`.
fn first_ink(line: &str, page: Option<(u8, u8, u8)>) -> Option<Color> {
    Painter::new(base(), false).on_page(page).paint(line)[0]
        .1
        .fg
}

const DARK_PAGE: (u8, u8, u8) = (0x17, 0x15, 0x1c);
const PAPER: (u8, u8, u8) = (0xfd, 0xf6, 0xe3);

/// A colour a program picked for its own background can be the page's: black
/// on a dark page, white on paper. That text takes the surface's ink, since a
/// row nobody can read says nothing.
#[test]
fn a_colour_that_would_vanish_into_the_page_takes_the_surfaces_ink() {
    let ink = base().fg;
    for (line, page) in [
        ("\u{1b}[38;2;0;0;0mx", DARK_PAGE),
        ("\u{1b}[30mx", DARK_PAGE),
        ("\u{1b}[38;5;16mx", DARK_PAGE),
        ("\u{1b}[38;5;234mx", DARK_PAGE),
        ("\u{1b}[97mx", PAPER),
        ("\u{1b}[38;2;255;255;255mx", PAPER),
        ("\u{1b}[38;5;231mx", (0xff, 0xff, 0xff)),
    ] {
        assert_eq!(first_ink(line, Some(page)), ink, "{line:?} over {page:?}");
    }
}

/// A colour that can be read is the program's to choose, and so is any colour
/// on a background it set itself, or where no page is painted at all.
#[test]
fn a_readable_colour_or_one_on_its_own_background_is_left_alone() {
    assert_eq!(
        first_ink("\u{1b}[32mx", Some(DARK_PAGE)),
        Some(Color::Indexed(2))
    );
    assert_eq!(
        first_ink("\u{1b}[38;2;255;80;80mx", Some(PAPER)),
        Some(Color::Rgb(255, 80, 80))
    );
    assert_eq!(
        first_ink("\u{1b}[30;47mx", Some(DARK_PAGE)),
        Some(Color::Indexed(0)),
        "black on the program's own white reads"
    );
    assert_eq!(
        first_ink("\u{1b}[38;2;0;0;0mx", None),
        Some(Color::Rgb(0, 0, 0)),
        "with no page painted the terminal's background is what it was chosen for"
    );
}

#[test]
fn text_with_no_sequences_is_drawn_in_the_base_style() {
    let mut painter = Painter::new(base(), false);
    let painted = painter.paint("plain text");
    assert_eq!(text(&painted), "plain text");
    assert!(painted.iter().all(|(_, style)| *style == base()));
}

/// The whole point: `ok` is green and the sequence that said so is not on the
/// row.
#[test]
fn a_colour_is_drawn_rather_than_written() {
    let mut painter = Painter::new(base(), false);
    let painted = painter.paint("\u{1b}[32;1mok\u{1b}[0mfail");
    assert_eq!(text(&painted), "okfail");
    let green = painted[0].1;
    assert_eq!(green.fg, Some(Color::Indexed(2)));
    assert!(green.add_modifier.contains(Modifier::BOLD));
    assert!(
        green.add_modifier.contains(Modifier::DIM),
        "the base is kept"
    );
    assert_eq!(painted[3].1, base(), "the reset is back to the surface");
}

/// A program sets a colour, prints, and resets at the end, so a line drawn on
/// its own has to know what the lines before it said.
#[test]
fn a_colour_carries_from_one_line_to_the_next() {
    let mut painter = Painter::new(base(), false);
    let first = painter.paint("\u{1b}[31mred");
    let second = painter.paint("still red\u{1b}[m");
    let third = painter.paint("plain");
    assert_eq!(first[0].1.fg, Some(Color::Indexed(1)));
    assert_eq!(second[0].1.fg, Some(Color::Indexed(1)));
    assert_eq!(third[0].1, base());
}

#[test]
fn a_256_colour_and_a_true_colour_are_read_whole() {
    let mut painter = Painter::new(base(), false);
    let indexed = painter.paint("\u{1b}[38;5;208morange\u{1b}[m");
    assert_eq!(indexed[0].1.fg, Some(Color::Indexed(208)));
    let rgb = painter.paint("\u{1b}[38;2;1;2;3mx\u{1b}[m");
    assert_eq!(rgb[0].1.fg, Some(Color::Rgb(1, 2, 3)));
    assert_eq!(text(&indexed), "orange");
}

/// A cursor move or an erase is not text: acting on it is beyond a block of
/// output, and drawing it is worse than dropping it.
#[test]
fn a_sequence_that_does_not_describe_text_is_dropped() {
    let mut painter = Painter::new(base(), false);
    let painted = painter.paint("\u{1b}[2K\u{1b}[1Akept");
    assert_eq!(text(&painted), "kept");
    assert_eq!(painted[0].1, base());
    assert_eq!(text(&painter.paint("cut\u{1b}[32")), "cut");
}

/// A true-colour pair is 33 bytes, and it is one sequence: a cap on the run
/// would leave the background behind and read its `255` as an attribute.
#[test]
fn a_long_parameter_run_is_still_one_sequence() {
    let mut painter = Painter::new(base(), false);
    let painted = painter.paint("\u{1b}[38;2;255;255;255;48;2;255;255;255mx");
    assert_eq!(text(&painted), "x");
    let style = painted[0].1;
    assert_eq!(style.fg, Some(Color::Rgb(255, 255, 255)));
    assert_eq!(style.bg, Some(Color::Rgb(255, 255, 255)));
}

/// A character-set sequence has intermediate bytes between the escape and the
/// byte that ends it; all of it is one thing, and none of it is text.
#[test]
fn a_sequence_with_intermediate_bytes_goes_whole() {
    let mut painter = Painter::new(base(), false);
    assert_eq!(
        text(&painter.paint("\u{1b}(B\u{1b}$(B\u{1b}#8kept")),
        "kept"
    );
    assert_eq!(text(&painter.paint("cut\u{1b}(")), "cut");
}

/// A plain frame has no colour to draw in, so the hues a program set are
/// dropped and the weight it asked for is not.
#[test]
fn a_plain_frame_keeps_the_weight_and_not_the_colour() {
    let mut painter = Painter::new(base(), true);
    let painted = painter.paint("\u{1b}[1;32;41mok\u{1b}[0m");
    let green = painted[0].1;
    assert_eq!(green.fg, base().fg);
    assert_eq!(green.bg, base().bg);
    assert!(green.add_modifier.contains(Modifier::BOLD));
}

/// Direction overrides draw nothing of their own and must not reorder the
/// colour a program asked for around them.
#[test]
fn a_direction_override_is_not_a_character() {
    let mut painter = Painter::new(base(), false);
    let painted = painter.paint("\u{1b}[32mok\u{202e}\u{2066}\u{1b}[0m");
    assert_eq!(text(&painted), "ok");
    assert_eq!(painted[0].1.fg, Some(Color::Indexed(2)));
}

#[test]
fn a_carriage_return_is_not_a_character() {
    let mut painter = Painter::new(base(), false);
    assert_eq!(text(&painter.paint("one\rtwo")), "onetwo");
    assert_eq!(text(&painter.paint("tab\tkept")), "tab\tkept");
}

#[test]
fn a_sequence_that_is_no_color_leaves_the_color() {
    let mut painter = Painter::new(base(), false);
    let painted =
        painter.paint("\u{1b}[32m\u{1b}[4:3ma\u{1b}[>4;2mb\u{1b}[38;5;300mc\u{1b}[38;2;1;2md");
    for (ch, style) in painted {
        assert_eq!(style.fg, Some(Color::Indexed(2)), "{ch}");
        assert!(style.add_modifier.contains(Modifier::UNDERLINED), "{ch}");
    }
    let painted = painter.paint("\u{1b}[38:2::255:0:0me");
    assert_eq!(painted[0].1.fg, Some(Color::Rgb(255, 0, 0)));
}
