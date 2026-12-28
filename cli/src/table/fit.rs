//! Fitting a table to the width of a terminal.
//!
//! What gives way, in order: columns the table can do without, the ends of long cells, and
//! session ids. When even that is too wide, each row becomes a block of its own with a line
//! for each column, so that nothing is lost where nothing would fit.

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::{Cell, Column, Gives, Ink, Role, printable};

const GAP: usize = 2;
/// The least of a cut cell that still says something.
pub(super) const LEAST: usize = 12;
/// The same for the text that a table is read for.
const LEAST_TITLE: usize = 20;
/// The same for a path, whose last folder is what tells it from others.
const LEAST_PATH: usize = 18;
/// How much of an id is shown: its time to the millisecond, and two characters more.
const SHORT_ID: usize = 12;

pub(super) fn table<C: Into<Column>, T: Into<Cell>>(
    columns: Vec<C>,
    rows: Vec<Vec<T>>,
    width: Option<usize>,
    ink: &Ink,
) -> String {
    laid_out(columns, rows, width, true, ink)
}

/// The same table, whose headers are only there when each row is a block, unless `headed`.
pub(super) fn laid_out<C: Into<Column>, T: Into<Cell>>(
    columns: Vec<C>,
    rows: Vec<Vec<T>>,
    width: Option<usize>,
    headed: bool,
    ink: &Ink,
) -> String {
    // Escaped first, so that widths are measured in what reaches the terminal.
    let mut columns: Vec<Column> = columns.into_iter().map(Into::into).collect();
    for column in &mut columns {
        column.header = printable(&column.header);
    }
    let safe = |cell: T| {
        let Cell { text, role } = cell.into();
        Cell {
            text: printable(&crate::style::paths(&text)),
            role,
        }
    };
    let mut rows: Vec<Vec<Cell>> = rows
        .into_iter()
        .map(|row| row.into_iter().map(safe).collect())
        .collect();
    let natural = |columns: &[Column], rows: &[Vec<Cell>]| -> Vec<usize> {
        (0..columns.len())
            .map(|at| {
                let cells = rows.iter().filter_map(|row| row.get(at));
                cells
                    .map(|cell| cell.text.width())
                    .chain([columns[at].header.width()])
                    .max()
                    .unwrap_or(0)
            })
            .collect()
    };
    let mut widths = natural(&columns, &rows);
    let mut left_out = Vec::new();
    if let Some(limit) = width {
        while total(&floors(&columns, &widths, LEAST_TITLE)) > limit
            && let Some(at) = columns.iter().rposition(|column| column.extra)
        {
            left_out.insert(0, columns.remove(at).header);
            widths.remove(at);
            for row in &mut rows {
                if at < row.len() {
                    row.remove(at);
                }
            }
        }
        match fitted(&columns, &widths, limit) {
            Some(fitted) => widths = fitted,
            None => return with_note(blocks(&columns, &rows, limit, ink), &left_out, limit, ink),
        }
    }

    let mut out = String::new();
    let headers: Vec<Cell> = columns
        .iter()
        .map(|column| (Role::Dim, column.header.clone()).into())
        .collect();
    for row in headed.then_some(&headers).into_iter().chain(&rows) {
        out.push_str(&lines(&columns, row, &widths, ink));
    }
    with_note(out, &left_out, width.unwrap_or(usize::MAX), ink)
}

fn total(widths: &[usize]) -> usize {
    widths.iter().sum::<usize>() + GAP * widths.len().saturating_sub(1)
}

/// The narrowest that each column may be, with `title` for the ones the table is read for.
fn floors(columns: &[Column], natural: &[usize], title: usize) -> Vec<usize> {
    let floor = |(column, natural): (&Column, &usize)| {
        let least = match column.gives {
            Gives::Nothing => return *natural,
            Gives::End => LEAST,
            Gives::Start => LEAST_PATH,
            Gives::Title | Gives::Wraps | Gives::TwoLines => title,
            Gives::Id => SHORT_ID,
        };
        least.max(column.header.width()).min(*natural)
    };
    columns.iter().zip(natural).map(floor).collect()
}

/// A width for each column so that the table keeps to `limit`, or `None` when it cannot.
fn fitted(columns: &[Column], natural: &[usize], limit: usize) -> Option<Vec<usize>> {
    if total(natural) <= limit {
        return Some(natural.to_vec());
    }
    let mut widths = floors(columns, natural, LEAST);
    let mut spare = limit.checked_sub(total(&widths))?;
    // The text gets twice the room of the rest. An id has no use for a few cells more, so
    // it is short, or whole once everything else is.
    while spare > 0 {
        let grows = (0..columns.len())
            .filter(|at| columns[*at].gives != Gives::Id && widths[*at] < natural[*at])
            .min_by_key(|at| match columns[*at].gives {
                Gives::Title | Gives::Wraps | Gives::TwoLines => widths[*at],
                _ => widths[*at] * 2,
            });
        let Some(at) = grows else { break };
        widths[at] += 1;
        spare -= 1;
    }
    for at in 0..columns.len() {
        let missing = natural[at] - widths[at];
        if columns[at].gives == Gives::Id && missing <= spare {
            widths[at] = natural[at];
            spare -= missing;
        }
    }
    Some(widths)
}

/// One row, on as many lines as its tallest cell.
fn lines(columns: &[Column], row: &[Cell], widths: &[usize], ink: &Ink) -> String {
    let cells: Vec<(Option<Role>, Vec<String>)> = row
        .iter()
        .enumerate()
        .map(|(at, cell)| (cell.role, shown(&cell.text, columns[at].gives, widths[at])))
        .collect();
    let height = cells.iter().map(|(_, cell)| cell.len()).max().unwrap_or(1);
    let mut out = String::new();
    for line in 0..height {
        // Written only ahead of a cell that says something, so no line ends in spaces.
        let mut gap = 0;
        for (at, (role, cell)) in cells.iter().enumerate() {
            let part = cell.get(line).map_or("", |part| part.trim_end());
            if !part.is_empty() {
                out.push_str(&" ".repeat(gap));
                gap = 0;
                out.push_str(&painted(ink, *role, part));
            }
            gap += widths[at].saturating_sub(part.width()) + GAP;
        }
        out.push('\n');
    }
    out
}

fn painted(ink: &Ink, role: Option<Role>, text: &str) -> String {
    role.map_or_else(|| text.to_owned(), |role| ink.paint(role, text))
}

/// What of `cell` stands in `width` cells.
fn shown(cell: &str, gives: Gives, width: usize) -> Vec<String> {
    if cell.width() <= width {
        return vec![cell.to_owned()];
    }
    match gives {
        Gives::Wraps => wrapped(cell, width),
        Gives::TwoLines => {
            let mut lines = wrapped(cell, width);
            if lines.len() > 2 {
                lines.truncate(2);
                let last = head(&lines[1], width.saturating_sub(1))
                    .trim_end()
                    .to_owned();
                lines[1] = format!("{last}\u{2026}");
            }
            lines
        }
        Gives::Id => vec![head(cell, width).to_owned()],
        Gives::Start => vec![format!("\u{2026}{}", tail(cell, width.saturating_sub(1)))],
        Gives::End | Gives::Title | Gives::Nothing => {
            let kept = head(cell, width.saturating_sub(1));
            vec![format!("{}\u{2026}", kept.trim_end())]
        }
    }
}

/// Each row as a block: a line for each column that has something to say.
fn blocks(columns: &[Column], rows: &[Vec<Cell>], limit: usize, ink: &Ink) -> String {
    let label = columns.iter().map(|column| column.header.width()).max();
    let label = label.unwrap_or(0) + GAP;
    let room = limit.saturating_sub(label).max(LEAST);
    let mut out = String::new();
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        for (column, cell) in columns
            .iter()
            .zip(row)
            .filter(|(_, cell)| !cell.text.is_empty())
        {
            for (line, text) in wrapped(&cell.text, room).iter().enumerate() {
                let header = if line == 0 {
                    column.header.as_str()
                } else {
                    ""
                };
                let gap = " ".repeat(label - header.width());
                if !header.is_empty() {
                    out.push_str(&ink.paint(Role::Dim, header));
                }
                out.push_str(&format!("{gap}{}\n", painted(ink, cell.role, text)));
            }
        }
    }
    out
}

fn with_note(mut table: String, left_out: &[String], limit: usize, ink: &Ink) -> String {
    if left_out.is_empty() {
        return table;
    }
    let note = format!(
        "Not shown at this width: {}. --json has everything.",
        left_out.join(", ")
    );
    table.push('\n');
    for line in wrapped(&note, limit) {
        table.push_str(&ink.paint(Role::Dim, &line));
        table.push('\n');
    }
    table
}

/// `text` in lines of at most `width` cells, broken between words where it can be.
pub(super) fn wrapped(text: &str, width: usize) -> Vec<String> {
    let width = width.max(2);
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let mut word = word;
        let gap = usize::from(!line.is_empty());
        if line.width() + gap + word.width() > width && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        while word.width() > width {
            let part = head(word, width);
            lines.push(part.to_owned());
            word = &word[part.len()..];
        }
        line.push_str(word);
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

/// The beginning of `text` that `width` cells hold.
fn head(text: &str, width: usize) -> &str {
    let mut used = 0;
    let end = text.char_indices().find(|(_, ch)| {
        used += ch.width().unwrap_or(0);
        used > width
    });
    &text[..end.map_or(text.len(), |(at, _)| at)]
}

/// The end of `text` that `width` cells hold.
fn tail(text: &str, width: usize) -> &str {
    let mut used = 0;
    let before = text.char_indices().rev().find(|(_, ch)| {
        used += ch.width().unwrap_or(0);
        used > width
    });
    &text[before.map_or(0, |(at, ch)| at + ch.len_utf8())..]
}

#[cfg(test)]
mod tests;
