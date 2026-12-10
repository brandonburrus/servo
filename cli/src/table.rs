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
        *cell = escape_cell(cell);
    }
    for row in &mut rows {
        for cell in row {
            *cell = escape_cell(cell);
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

/// A cell as text a terminal cannot act on.
///
/// A cell can hold what a filesystem or a config file allowed, so a raw ESC or C1
/// sequence in one would let a listing clear the screen or spoof the row below it.
/// The characters are escaped rather than dropped, so the listing still shows what
/// the value holds: `\u{...}` spells each code point the way Rust does and needs no
/// parser state to read. `char::is_control` is the predicate, and it already
/// covers everything that matters here — C0 (`\u{0}`–`\u{1f}`, which is where a
/// newline and a tab live), DEL (`\u{7f}`) and the C1 range (`\u{80}`–`\u{9f}`).
fn escape_cell(text: &str) -> String {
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
