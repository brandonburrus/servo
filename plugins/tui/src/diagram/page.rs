//! A sheet of cells to draw a diagram on.

use ratatui::style::Modifier;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::outline::{Cell, joined};
use super::{Part, Piece};

/// The most rows and columns a drawing takes, whatever its source asks for.
const LARGEST: usize = 1000;

/// Cells by row and column. It grows as it is drawn on, and what is drawn last wins.
#[derive(Default)]
pub(super) struct Page {
    rows: Vec<Vec<Cell>>,
}

impl Page {
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// Write `text` from column `x` of row `y`, and return the column after it.
    pub(super) fn put(&mut self, x: usize, y: usize, text: &str, part: Part) -> usize {
        self.write(x, y, text, part, Modifier::empty())
    }

    pub(super) fn bold(&mut self, x: usize, y: usize, text: &str, part: Part) -> usize {
        self.write(x, y, text, part, Modifier::BOLD)
    }

    /// Write `text` across what is there: a bar goes on behind it.
    pub(super) fn across(&mut self, x: usize, y: usize, text: &str, part: Part) {
        for (x, glyph) in (x..).zip(text.chars()) {
            let cell = self.rows.get(y).and_then(|row| row.get(x));
            let behind = cell.and_then(|cell| match cell.glyph() {
                '█' => Some(cell.part),
                _ => cell.behind,
            });
            self.put(x, y, glyph.encode_utf8(&mut [0; 4]), part);
            if let Some(cell) = self.rows.get_mut(y).and_then(|row| row.get_mut(x)) {
                cell.behind = behind;
            }
        }
    }

    fn write(&mut self, x: usize, y: usize, text: &str, part: Part, emphasis: Modifier) -> usize {
        let mut at = x;
        for glyph in crate::cells::clusters(text) {
            // A control character has no width and no place in a drawing.
            if glyph.chars().any(char::is_control) {
                continue;
            }
            let width = crate::cells::width(glyph);
            if width == 0 {
                if at > x && y < self.rows.len() {
                    let before = self.rows[y][x..at].iter_mut();
                    if let Some(cell) = before.rev().find(|cell| !cell.text.is_empty()) {
                        cell.text.push_str(glyph);
                    }
                }
                continue;
            }
            if y >= LARGEST || at + width > LARGEST {
                return at;
            }
            if self.rows.len() <= y {
                self.rows.resize_with(y + 1, Vec::new);
            }
            let row = &mut self.rows[y];
            if row.len() < at + width {
                row.resize_with(at + width, Cell::blank);
            }
            row[at] = Cell::new(glyph.to_string(), part, emphasis);
            for rest in &mut row[at + 1..at + width] {
                *rest = Cell::new(String::new(), part, emphasis);
            }
            at += width;
        }
        at
    }

    /// Write `text` in the middle of `width` columns from `x`.
    pub(super) fn centred(&mut self, x: usize, y: usize, width: usize, text: &str, part: Part) {
        self.put(x + width.saturating_sub(text.width()) / 2, y, text, part);
    }

    /// The title of a drawing, on its first row, and the row its body starts on.
    pub(super) fn title(&mut self, title: Option<&str>) -> usize {
        let Some(title) = title.filter(|title| !title.is_empty()) else {
            return 0;
        };
        self.bold(0, 0, title, Part::Text);
        2
    }

    /// A frame with round corners.
    pub(super) fn frame(&mut self, x: usize, y: usize, width: usize, height: usize, part: Part) {
        let across = "─".repeat(width.saturating_sub(2));
        self.put(x, y, &format!("╭{across}╮"), part);
        for row in y + 1..y + height.saturating_sub(1) {
            self.put(x, row, "│", part);
            self.put(x + width - 1, row, "│", part);
        }
        self.put(x, y + height - 1, &format!("╰{across}╯"), part);
    }

    /// Whether every one of `width` cells from here is empty.
    pub(super) fn is_free(&self, x: usize, y: usize, width: usize) -> bool {
        (x..x + width).all(|x| {
            let cell = self.rows.get(y).and_then(|row| row.get(x));
            cell.is_none_or(|cell| cell.text == " ")
        })
    }

    /// The cells of the first row.
    pub(super) fn into_row(mut self) -> Vec<Cell> {
        self.rows.drain(..).next().unwrap_or_default()
    }

    /// The rows drawn, or nothing when one is wider than `width`.
    pub(super) fn within(self, width: usize) -> Option<Vec<Vec<Piece>>> {
        let rows: Vec<Vec<Piece>> = self.rows.into_iter().map(joined).collect();
        let fits = |row: &Vec<Piece>| {
            let columns: usize = row.iter().map(|piece| piece.text.width()).sum();
            columns <= width
        };
        (rows.len() < LARGEST && rows.iter().all(fits)).then_some(rows)
    }
}

/// `text` over rows of at most `width` columns, broken between words. A word that is
/// longer than a row goes on over the next ones.
pub(super) fn wrapped(text: &str, width: usize) -> Vec<String> {
    let width = width.max(2);
    let mut rows = Vec::new();
    for line in text.split('\n') {
        let mut row = String::new();
        for word in line.split_whitespace() {
            if !row.is_empty() && row.width() + 1 + word.width() > width {
                rows.push(std::mem::take(&mut row));
            }
            if !row.is_empty() {
                row.push(' ');
            }
            for glyph in word.chars() {
                if row.width() + glyph.width().unwrap_or(0) > width {
                    rows.push(std::mem::take(&mut row));
                }
                row.push(glyph);
            }
        }
        if !row.is_empty() {
            rows.push(row);
        }
    }
    if rows.is_empty() {
        rows.push(String::new());
    }
    rows
}

/// The columns of the widest of `texts`.
pub(super) fn widest<'a>(texts: impl IntoIterator<Item = &'a str>) -> usize {
    texts
        .into_iter()
        .map(UnicodeWidthStr::width)
        .max()
        .unwrap_or(0)
}

/// `text` with spaces before it to `width` columns.
pub(super) fn right(text: &str, width: usize) -> String {
    let pad = width.saturating_sub(text.width());
    format!("{}{text}", " ".repeat(pad))
}

/// `cells` of a filled bar, to an eighth of a cell.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the length is held between nothing and the widest page"
)]
pub(super) fn bar(cells: f64) -> String {
    const PARTS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    let eighths = (cells.clamp(0.0, 1000.0) * 8.0).round() as usize;
    format!("{}{}", "█".repeat(eighths / 8), PARTS[eighths % 8])
}
