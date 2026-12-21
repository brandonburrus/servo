//! Reading a command's output as text rather than as terminal input.
//!
//! A program that colours its output writes escape sequences into the same bytes
//! it writes its words into, and so do the programs that move a cursor to redraw a
//! progress bar. A terminal acts on them; the places that read output as text — the
//! transcript the model is shown, and the surface that draws it — have nothing to
//! act with, and would otherwise carry the machinery into what is read: `\x1b[32;1m`
//! in front of the line it colours is tokens spent on a colour neither reader sees.
//!
//! The bytes are not rewritten where they arrive: what a command wrote is what a
//! surface may still choose to colour, and this is the reading of it, not the record
//! of it.

use std::borrow::Cow;

/// `ESC`, the one byte that starts a sequence a terminal acts on.
const ESC: char = '\u{1b}';

/// The text a reader sees, with the terminal's own instructions taken out.
///
/// Control characters go too, since none of them mean anything to a reader: a line
/// cut short by `\r` overwrote what came before it on a terminal and reads as one
/// line of text, and a tab stays because it is the one that lines text up.
#[must_use]
pub fn without_escapes(text: &str) -> Cow<'_, str> {
    clean(text, false)
}

/// `text` as a terminal surface may safely draw it: [`without_escapes`], with
/// bidirectional formatting characters removed too.
///
/// The direction overrides control the order the words are drawn in without
/// changing the words themselves, so the screen can show one thing while the
/// text is another. A surface draws the text it was given, in the direction it
/// lays out, and never carries these through.
#[must_use]
pub fn display_safe(text: &str) -> Cow<'_, str> {
    clean(text, true)
}

fn clean(text: &str, strip_bidi: bool) -> Cow<'_, str> {
    let unsafe_char = |c: char| is_control(c) || (strip_bidi && is_bidi(c));
    if !text.contains(ESC) && !text.contains(unsafe_char) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != ESC {
            if !unsafe_char(c) {
                out.push(c);
            }
            continue;
        }
        match chars.next() {
            // A control sequence: parameters, then one byte that ends it.
            Some('[') => {
                for c in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&c) {
                        break;
                    }
                }
            }
            // A string the terminal writes elsewhere — a title, a device reply —
            // ended by `BEL` or by `ESC \`.
            Some(']' | 'P' | 'X' | '^' | '_') => {
                while let Some(c) = chars.next() {
                    match c {
                        '\u{7}' => break,
                        ESC => {
                            chars.next();
                            break;
                        }
                        _ => {}
                    }
                }
            }
            // Every other sequence is the escape byte, then any run of intermediate
            // bytes, then the byte that ends it: `ESC ( B` names a character set
            // with one intermediate byte, and `ESC $ ( B` names one with two. A
            // trailing `ESC` ends the text it can no longer describe.
            Some(c) if ('\u{20}'..='\u{2f}').contains(&c) => {
                for c in chars.by_ref() {
                    if ('\u{30}'..='\u{7e}').contains(&c) {
                        break;
                    }
                }
            }
            Some(_) | None => {}
        }
    }
    Cow::Owned(out)
}

/// Characters that tell a terminal what to do rather than say anything.
fn is_control(c: char) -> bool {
    match c {
        '\n' | '\t' => false,
        c => c.is_control(),
    }
}

/// Directional formatting characters that reorder what the reader sees.
fn is_bidi(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

#[cfg(test)]
mod tests {
    use super::without_escapes;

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
}
