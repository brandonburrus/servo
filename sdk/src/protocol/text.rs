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

/// `text` on one line that is [`display_safe`], with at most `most` characters.
#[must_use]
pub fn one_line(text: &str, most: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let line = display_safe(&words.join(" ")).trim().to_owned();
    if line.chars().count() <= most {
        return line;
    }
    let cut = line.chars().take(most.saturating_sub(1));
    cut.chain(['…']).collect()
}

/// The last `most` bytes of `text` at most, from the start of a character.
#[must_use]
pub fn end_of(text: &str, most: usize) -> &str {
    let mut from = text.len().saturating_sub(most);
    while !text.is_char_boundary(from) {
        from += 1;
    }
    &text[from..]
}

/// Whether `text` has only visible ASCII, spaces, tabs, and line feeds, which need no
/// care anywhere. Most text does, and this tells many bytes at a time.
#[must_use]
pub fn is_plain(text: &str) -> bool {
    text.as_bytes().chunks(4096).all(|bytes| {
        let plain = |byte: u8| matches!(byte, b' '..=b'~' | b'\t' | b'\n');
        bytes.iter().fold(true, |all, &byte| all & plain(byte))
    })
}

fn clean(text: &str, strip_bidi: bool) -> Cow<'_, str> {
    if is_plain(text) {
        return Cow::Borrowed(text);
    }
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

/// Whether a character has no glyph of its own, so that drawing it hides it: the format
/// characters of Unicode (`Cf`: bidirectional marks and overrides, zero-width and joiner
/// characters, word joiners, soft hyphens, tag characters) and the line and paragraph
/// separators.
///
/// Text that a person reads to judge something cannot let a tag character spell out an
/// instruction in nothing at all, or a bidirectional override reorder what is read. The
/// one exception is the zero-width joiner, which an emoji sequence is made of and which is
/// drawn, as part of the emoji, by the terminal that has one.
#[must_use]
pub fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{600}'..='\u{605}'
            | '\u{61c}'
            | '\u{6dd}'
            | '\u{70f}'
            | '\u{890}'..='\u{891}'
            | '\u{8e2}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200c}'
            | '\u{200e}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}'
    )
}

/// Whether a reader could not see `character`, or would take it for something else:
/// what a terminal acts on, what turns the direction of the words around it, what
/// takes no room, and every space that is not the ordinary one.
///
/// It holds more than [`is_invisible`], for text a person agrees to rather than only
/// reads: a joiner is part of an emoji there, and of no command.
#[must_use]
pub fn is_hidden(character: char) -> bool {
    is_invisible(character)
        || character.is_control()
        || (character.is_whitespace() && character != ' ')
        || matches!(
            character,
            '\u{34f}'
                | '\u{115f}'..='\u{1160}'
                | '\u{17b4}'..='\u{17b5}'
                | '\u{180b}'..='\u{180f}'
                | '\u{200d}'
                | '\u{2065}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{ffa0}'
                | '\u{fff0}'..='\u{fff8}'
                | '\u{e0000}'..='\u{e0fff}'
        )
}

#[cfg(test)]
mod tests;
