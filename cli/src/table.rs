//! The plain-text table a listing prints.
//!
//! Columns are two spaces apart, the last column is not padded, and the header
//! is a row like any other, so a listing with no rows still says what its
//! columns are.

use std::fmt::Write as _;

/// Rows under headers, in one aligned block.
pub(crate) fn render(mut headers: Vec<String>, mut rows: Vec<Vec<String>>) -> String {
    // Escaped first, so the widths below and the padding are measured in the
    // characters that reach the terminal.
    for cell in &mut headers {
        *cell = printable(cell);
    }
    for row in &mut rows {
        for cell in row {
            *cell = printable(cell);
        }
    }

    let columns = headers.len();
    let mut widths: Vec<usize> = headers.iter().map(|text| text.chars().count()).collect();
    for row in &rows {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(cell.chars().count());
        }
    }

    let mut out = String::new();
    for row in std::iter::once(headers).chain(rows) {
        let mut line = String::new();
        for (index, cell) in row.iter().enumerate() {
            line.push_str(cell);
            if index + 1 < columns {
                for _ in 0..widths[index] - cell.chars().count() + 2 {
                    line.push(' ');
                }
            }
        }
        // A row whose last cell is empty would otherwise end in its separators.
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// Text a terminal cannot act on.
///
/// Anything the CLI prints from a stored session or a config file can hold what a
/// filesystem, a log, or a config file allowed, so a raw ESC or C1 sequence in it
/// would let a line clear the screen, move the cursor, or spoof the line below it,
/// and a bidirectional override would draw the words in another order than they
/// are in. The characters are escaped rather than dropped, so the output still
/// shows what the value holds: `\u{...}` spells each code point the way Rust does
/// and needs no parser state to read. `char::is_control` covers C0 (`\u{0}`–
/// `\u{1f}`, which is where a newline and a tab live), DEL (`\u{7f}`) and the C1
/// range (`\u{80}`–`\u{9f}`); the bidirectional formatting characters are not
/// controls to Unicode and are named by [`is_bidi`].
///
/// A table cell is the first caller; `session inspect` is the other, for the
/// fields its reports take from the log and for a refusal's own text. The
/// verified request body is the one thing that is printed verbatim: it is the
/// bytes that were hashed, so it is not the CLI's to re-spell.
pub(crate) fn printable(text: &str) -> String {
    spell(text, |ch| ch.is_control() || is_bidi(ch))
}

/// The same escape, except that line breaks survive.
///
/// A reply's text and reasoning are multi-line prose, so `\n` stays a newline;
/// every other control character — `\r` included — is spelled, because a lone
/// carriage return can still rewrite the line it starts on.
pub(crate) fn printable_lines(text: &str) -> String {
    spell(text, |ch| ch != '\n' && (ch.is_control() || is_bidi(ch)))
}

/// The same escape for bidirectional controls alone, for text whose tabs and
/// line breaks are its layout.
pub(crate) fn printable_bidi(text: &str) -> String {
    spell(text, is_bidi)
}

/// JSON with its bidirectional controls, DEL, and C1 controls written as `\uXXXX`.
///
/// JSON leaves them as they are, and `--json` output is read on terminals too.
/// They can only stand inside a string, so the escape changes no value a parser
/// reads. The controls JSON takes outside one are whitespace, which is its layout.
pub(crate) fn printable_json(json: String) -> String {
    let unsafe_char = |ch: char| is_bidi(ch) || (ch.is_control() && !ch.is_ascii_whitespace());
    if !json.chars().any(unsafe_char) {
        return json;
    }
    let mut escaped = String::with_capacity(json.len());
    for ch in json.chars() {
        if unsafe_char(ch) {
            let _ = write!(escaped, "\\u{:04x}", ch as u32);
        } else {
            escaped.push(ch);
        }
    }
    escaped
}

fn spell(text: &str, unsafe_char: impl Fn(char) -> bool) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if unsafe_char(ch) {
            let _ = write!(escaped, "\\u{{{:x}}}", ch as u32);
        } else {
            escaped.push(ch);
        }
    }
    escaped
}

/// Whether `ch` reorders what a terminal draws: what `display_safe` removes
/// beyond the controls, so the two cannot name different sets.
fn is_bidi(ch: char) -> bool {
    !ch.is_control() && servo_agent_sdk::display_safe(ch.encode_utf8(&mut [0; 4])).is_empty()
}

#[cfg(test)]
mod tests;
