//! The table a listing prints.
//!
//! Columns are two spaces apart, the last column is not padded, and the header is a row
//! like any other, so a listing with no rows still says what its columns are. On a
//! terminal the table keeps to its width (`table/fit.rs`), because one that wraps cannot be read.
//! Everywhere else every cell is whole.

mod fit;

use std::fmt::Write as _;
use std::io::IsTerminal;

use servo_agent_plugin_sdk::palette::Role;

use crate::style::Ink;

/// What a column does when the terminal is too narrow for all of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Gives {
    /// Nothing: a name to copy, a time, or a count.
    Nothing,
    /// It is cut at its end.
    End,
    /// It is cut at its start, since a path is told from others by its end.
    Start,
    /// The text that the table is read for: cut at its end, after the other columns.
    Title,
    /// It goes on below itself, for what is of no use in part.
    Wraps,
    /// The same for two lines, and then it is cut: a description, or a long value.
    TwoLines,
    /// A session id, of which the beginning is enough for every command.
    Id,
}

/// One column: its header, and how it gives way.
#[derive(Clone, Debug)]
pub(crate) struct Column {
    header: String,
    gives: Gives,
    /// Left out before any other column gets too narrow to be read.
    extra: bool,
}

impl From<String> for Column {
    fn from(header: String) -> Self {
        column(header, Gives::Nothing)
    }
}

pub(crate) fn column(header: impl Into<String>, gives: Gives) -> Column {
    Column {
        header: header.into(),
        gives,
        extra: false,
    }
}

impl Column {
    /// The same column, which the table can do without.
    pub(crate) fn extra(self) -> Self {
        Self {
            extra: true,
            ..self
        }
    }
}

/// What stands in one column of a row, in a role of the theme when it has one.
#[derive(Clone, Debug)]
pub(crate) struct Cell {
    text: String,
    role: Option<Role>,
}

impl From<String> for Cell {
    fn from(text: String) -> Self {
        Self { text, role: None }
    }
}

impl From<(Role, String)> for Cell {
    fn from((role, text): (Role, String)) -> Self {
        Self {
            text,
            role: Some(role),
        }
    }
}

/// Rows under headers, in one aligned block for stdout.
pub(crate) fn render<C: Into<Column>, T: Into<Cell>>(columns: Vec<C>, rows: Vec<Vec<T>>) -> String {
    let width = width_of(&std::io::stdout());
    fit::table(columns, rows, width, &crate::style::stdout_ink())
}

/// The same for a message on stderr that indents each line by `indent`.
pub(crate) fn render_message<C: Into<Column>, T: Into<Cell>>(
    columns: Vec<C>,
    rows: Vec<Vec<T>>,
    indent: usize,
) -> String {
    let width = width_of(&std::io::stderr()).map(|width| width.saturating_sub(indent));
    fit::table(columns, rows, width, &Ink::plain_text())
}

/// Rows for stdout below a heading that says what they are: without a line of headers, and
/// each line `indent` cells in.
pub(crate) fn render_below<C: Into<Column>, T: Into<Cell>>(
    columns: Vec<C>,
    rows: Vec<Vec<T>>,
    indent: usize,
) -> String {
    let width = width_of(&std::io::stdout()).map(|width| width.saturating_sub(indent));
    let text = fit::laid_out(columns, rows, width, false, &crate::style::stdout_ink());
    indented(&text, indent)
}

fn indented(text: &str, indent: usize) -> String {
    let space = " ".repeat(indent);
    let line = |line: &str| match line.is_empty() {
        true => "\n".to_owned(),
        false => format!("{space}{line}\n"),
    };
    text.lines().map(line).collect()
}

/// `text` for stdout behind something `indent` cells wide: on a terminal, the lines it takes
/// more begin below its first word.
pub(crate) fn hanging(indent: usize, text: &str) -> String {
    match width_of(&std::io::stdout()) {
        Some(width) => fit::wrapped(text, width.saturating_sub(indent).max(fit::LEAST))
            .join(&format!("\n{}", " ".repeat(indent))),
        None => text.to_owned(),
    }
}

/// How many cells wide `stream` is, when it is a terminal that a person reads.
fn width_of(stream: &impl IsTerminal) -> Option<usize> {
    // A test binary's streams are the harness's.
    if cfg!(test) || std::env::var_os("SERVO_BASH").is_some() || !stream.is_terminal() {
        return None;
    }
    crate::doctor::terminal_size().map(|(columns, _)| usize::from(columns))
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

/// The same escape, except that tabs and line breaks survive, for text whose layout they
/// are.
pub(crate) fn printable_layout(text: &str) -> String {
    spell(text, |ch| {
        ch != '\n' && ch != '\t' && (ch.is_control() || is_bidi(ch))
    })
}

/// JSON with its bidirectional controls, DEL, and C1 controls written as `\uXXXX`.
///
/// JSON leaves them as they are, and `--json` output is read on terminals too.
/// They can only stand inside a string, so the escape changes no value a parser
/// reads. The controls JSON takes outside one are whitespace, which is its layout.
pub(crate) fn printable_json(json: String) -> String {
    let unsafe_char = |ch: char| is_bidi(ch) || (ch.is_control() && !ch.is_ascii_whitespace());
    if servo_agent_plugin_sdk::protocol::is_plain(&json) || !json.chars().any(unsafe_char) {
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
    !ch.is_control() && servo_agent_plugin_sdk::display_safe(ch.encode_utf8(&mut [0; 4])).is_empty()
}

#[cfg(test)]
mod tests;
