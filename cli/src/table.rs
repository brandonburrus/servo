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
/// would let a line clear the screen, move the cursor, or spoof the line below it.
/// The characters are escaped rather than dropped, so the output still shows what
/// the value holds: `\u{...}` spells each code point the way Rust does and needs
/// no parser state to read. `char::is_control` is the predicate, and it already
/// covers everything that matters here — C0 (`\u{0}`–`\u{1f}`, which is where a
/// newline and a tab live), DEL (`\u{7f}`) and the C1 range (`\u{80}`–`\u{9f}`).
///
/// A table cell is the first caller; `session inspect` is the other, for the
/// fields its reports take from the log and for a refusal's own text. The
/// verified request body is the one thing that is printed verbatim: it is the
/// bytes that were hashed, so it is not the CLI's to re-spell.
pub(crate) fn printable(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_control() {
            let _ = write!(escaped, "\\u{{{:x}}}", ch as u32);
        } else {
            escaped.push(ch);
        }
    }
    escaped
}

/// The same escape, except that line breaks survive.
///
/// A reply's text and reasoning are multi-line prose, so `\n` stays a newline;
/// every other control character — `\r` included — is spelled, because a lone
/// carriage return can still rewrite the line it starts on.
pub(crate) fn printable_lines(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '\n' {
            escaped.push(ch);
        } else if ch.is_control() {
            let _ = write!(escaped, "\\u{{{:x}}}", ch as u32);
        } else {
            escaped.push(ch);
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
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
}
