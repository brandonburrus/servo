use super::{end_of, one_line, without_escapes};

#[test]
fn text_without_escapes_is_the_same_text() {
    assert_eq!(without_escapes("plain\ntext\there"), "plain\ntext\there");
    assert!(matches!(
        without_escapes("plain"),
        std::borrow::Cow::Borrowed(_)
    ));
}

/// The colour a program set is an instruction, and the word it coloured is the
/// output: the model reads the word, the way a person's eye does.
#[test]
fn a_colour_is_taken_out_and_the_words_it_coloured_are_kept() {
    assert_eq!(without_escapes("\u{1b}[32;1mgreen\u{1b}[0m"), "green");
    assert_eq!(
        without_escapes("fail: \u{1b}[1;31mone test\u{1b}[0m failed\n"),
        "fail: one test failed\n"
    );
    // `38;5;n` and `38;2;r;g;b` are parameters like any other.
    assert_eq!(without_escapes("\u{1b}[38;5;208mx\u{1b}[0m"), "x");
    assert_eq!(without_escapes("\u{1b}[38;2;1;2;3mx\u{1b}[0m"), "x");
}

/// A title is set for the terminal rather than for the reader, and a progress
/// bar's redraws are the same line over and over: neither is news.
#[test]
fn a_string_the_terminal_writes_elsewhere_goes_whole() {
    assert_eq!(without_escapes("\u{1b}]0;cargo test\u{7}done"), "done");
    assert_eq!(without_escapes("\u{1b}]0;title\u{1b}\\done"), "done");
    let progress = "\u{1b}[2K\r 10%\u{1b}[2K\r100%";
    assert_eq!(without_escapes(progress), " 10%100%");
}

/// A sequence that was cut off by the end of the output ends there: drawing
/// what is left of it would put the parameters on the screen as text.
#[test]
fn a_sequence_cut_short_takes_nothing_after_it() {
    assert_eq!(without_escapes("one\u{1b}[32"), "one");
    assert_eq!(without_escapes("one\u{1b}"), "one");
    assert_eq!(without_escapes("one\u{1b}]8;;http://"), "one");
}

/// A sequence that names a character set carries its intermediate bytes before
/// the byte that ends it, and every one of them goes: a program that resets the
/// charset leaves no letter behind on the line.
#[test]
fn an_intermediate_byte_run_goes_with_its_sequence() {
    assert_eq!(without_escapes("one\u{1b}(Btwo"), "onetwo");
    assert_eq!(without_escapes("one\u{1b}$(Btwo"), "onetwo");
    assert_eq!(without_escapes("one\u{1b}#8two"), "onetwo");
    assert_eq!(without_escapes("one\u{1b}("), "one");
}

/// A `\r` is a cart return rather than a character, and a line that ends `\r\n`
/// is a line: the newline it came with is kept.
#[test]
fn a_carriage_return_is_not_part_of_the_line() {
    assert_eq!(without_escapes("one\r\ntwo\r\n"), "one\ntwo\n");
    assert_eq!(without_escapes("a\u{7}b"), "ab");
}

#[test]
fn display_safe_removes_bidi_formatting_too() {
    assert_eq!(
        super::display_safe("plain\nwords\ttab"),
        "plain\nwords\ttab"
    );
    let text = "a\u{202e}b\u{2066}c\u{1b}[31md\u{2069}e\u{202a}f\u{2067}g\u{202b}h\u{2068}i\u{202c}j\u{202d}k";
    assert_eq!(super::display_safe(text), "abcdefghijk");
}

#[test]
fn a_character_without_a_glyph_is_invisible() {
    for hidden in [
        '\u{ad}',
        '\u{61c}',
        '\u{200b}',
        '\u{200f}',
        '\u{2028}',
        '\u{202e}',
        '\u{2060}',
        '\u{2069}',
        '\u{feff}',
        '\u{e0049}',
    ] {
        assert!(super::is_invisible(hidden), "{hidden:?}");
    }
}

#[test]
fn letters_marks_and_the_joiner_of_an_emoji_are_visible() {
    for drawn in ['a', ' ', 'é', '\u{301}', '日', '🙂', '\u{200d}', '\u{fe0f}'] {
        assert!(!super::is_invisible(drawn), "{drawn:?}");
    }
}

#[test]
fn whatever_is_invisible_or_only_looks_like_a_space_is_hidden() {
    for hidden in [
        '\n',
        '\t',
        '\u{1b}',
        '\u{a0}',
        '\u{3000}',
        '\u{2800}',
        '\u{3164}',
        '\u{200d}',
        '\u{fe0f}',
        '\u{200b}',
        '\u{202e}',
        '\u{2028}',
        '\u{feff}',
        '\u{e0049}',
    ] {
        assert!(super::is_hidden(hidden), "{hidden:?}");
    }
}

/// The one is for text a person reads, the other for text they agree to, so what the
/// first will not show the second must not pass over.
#[test]
fn everything_invisible_is_hidden() {
    let missed: Vec<char> = ('\0'..=char::MAX)
        .filter(|&character| super::is_invisible(character) && !super::is_hidden(character))
        .collect();
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn letters_marks_and_the_ordinary_space_are_not_hidden() {
    for shown in ['a', ' ', '*', 'é', '\u{301}', '日', '🙂'] {
        assert!(!super::is_hidden(shown), "{shown:?}");
    }
}

#[test]
fn a_line_is_cut_by_characters_and_an_end_by_bytes() {
    assert_eq!(one_line(" one\n\ttwo ", 7), "one two");
    assert_eq!(one_line("ünïcode", 4), "ünï…");
    assert_eq!(end_of("aü", 1), "", "no half of a character");
    assert_eq!(end_of("aü", 2), "ü");
    assert_eq!(end_of("aü", 9), "aü");
}
