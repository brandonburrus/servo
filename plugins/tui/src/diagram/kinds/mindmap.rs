//! A mindmap as a tree from left to right, or from top to bottom where that is too wide.

use super::super::page::{Page, widest, wrapped};
use super::super::read::{Entry, Source, text, tree};
use super::{Part, Rows, series};

/// The columns a node's text is broken at.
const NODE: usize = 28;

/// What the shapes of a node's text are written with, the longest first.
const SHAPES: [(&str, &str); 7] = [
    ("((", "))"),
    ("{{", "}}"),
    ("))", "(("),
    ("[", "]"),
    ("(", ")"),
    (")", "("),
    ("`", "`"),
];

struct Map {
    entries: Vec<Entry>,
    names: Vec<String>,
}

pub(super) fn draw(source: Source, width: usize) -> Rows {
    // A class or an icon is about the node above it, and says nothing by itself.
    let lines = source.lines.iter().filter(|line| {
        !line.trim_start().starts_with(":::") && !line.trim_start().starts_with("::icon")
    });
    let entries = tree(lines)?;
    if entries
        .iter()
        .filter(|entry| entry.parent.is_none())
        .count()
        != 1
    {
        return None;
    }
    let names = entries.iter().map(|entry| name_of(&entry.text)).collect();
    let map = Map { entries, names };
    let title = source.title.as_deref();

    let mut page = Page::new();
    let top = page.title(title);
    map.across(&mut page, 0, 0, top, Part::Terminal);
    page.within(width).or_else(|| {
        let mut page = Page::new();
        let top = page.title(title);
        map.down(&mut page, top, width);
        page.within(width)
    })
}

impl Map {
    /// The tone of the `index`th child of `parent`: its own under the root, and its
    /// parent's anywhere else.
    fn tone(&self, parent: usize, index: usize, above: Part) -> Part {
        if self.entries[parent].parent.is_none() {
            series(index)
        } else {
            above
        }
    }

    /// The rows a node and what is under it take.
    fn height(&self, node: usize) -> usize {
        let own = wrapped(&self.names[node], NODE).len();
        let children = &self.entries[node].children;
        let below: usize = children.iter().map(|child| self.height(*child)).sum();
        // The branches of the root stand apart from each other.
        let apart = if self.entries[node].parent.is_none() {
            children.len().saturating_sub(1)
        } else {
            0
        };
        let frame = if self.entries[node].parent.is_none() {
            2
        } else {
            0
        };
        (own + frame).max(below + apart)
    }

    /// Draw a node and what is under it, and return the row that a line joins it at.
    fn across(&self, page: &mut Page, node: usize, x: usize, y: usize, tone: Part) -> usize {
        let rows = wrapped(&self.names[node], NODE);
        let columns = widest(rows.iter().map(String::as_str));
        let is_root = self.entries[node].parent.is_none();
        let children = &self.entries[node].children;
        let end = x + columns + if is_root { 4 } else { 1 };

        let mut joins = Vec::new();
        let mut at = y;
        for (index, child) in children.iter().enumerate() {
            let tone = self.tone(node, index, tone);
            joins.push(self.across(page, *child, end + 5, at, tone));
            at += self.height(*child) + usize::from(is_root);
        }
        let middle = match (joins.first(), joins.last()) {
            (Some(first), Some(last)) => first.midpoint(*last),
            _ => y + self.height(node).saturating_sub(1) / 2,
        };
        // A text of several rows has to stay inside of the rows of its node.
        let half = (rows.len() - 1) / 2 + usize::from(is_root);
        let first = middle.saturating_sub(half).max(y);
        let middle = first + half;

        if is_root {
            page.frame(x, first, columns + 4, rows.len() + 2, Part::Line);
        }
        for (row, text) in (first + usize::from(is_root)..).zip(&rows) {
            if is_root {
                page.centred(x + 2, row, columns, text, tone);
            } else if children.is_empty() {
                page.put(x, row, text, tone);
            } else {
                page.bold(x, row, text, tone);
            }
        }
        if let (Some(top), Some(bottom)) = (joins.first(), joins.last()) {
            if is_root {
                page.put(end - 1, middle, "├", Part::Line);
            }
            page.put(end, middle, "──", Part::Line);
            let (top, bottom) = (*top.min(&middle), *bottom.max(&middle));
            for row in top..=bottom {
                let line = match (row > top, row < bottom, joins.contains(&row), row == middle) {
                    (true, true, true, true) => "┼",
                    (true, true, true, false) => "├",
                    (true, true, false, true) => "┤",
                    (true, true, false, false) => "│",
                    (false, true, true, true) => "┬",
                    (false, true, true, false) => "╭",
                    (false, true, false, _) => "╮",
                    (true, false, true, true) => "┴",
                    (true, false, true, false) => "╰",
                    (true, false, false, _) => "╯",
                    (false, false, _, _) => "─",
                };
                let x = page.put(end + 2, row, line, Part::Line);
                if joins.contains(&row) {
                    page.put(x, row, "─", Part::Line);
                }
            }
        }
        middle
    }

    /// Draw the tree with one node under the other.
    fn down(&self, page: &mut Page, top: usize, width: usize) {
        // Each node that waits, with its tone, what stands left of it, and whether it
        // is the last one of its parent.
        let mut waiting = vec![(0, Part::Terminal, String::new(), true)];
        let mut y = top;
        while let Some((node, tone, before, last)) = waiting.pop() {
            let is_root = self.entries[node].parent.is_none();
            let children = &self.entries[node].children;
            let (line, under) = match (is_root, last) {
                (true, _) => ("", ""),
                (false, true) => ("╰─ ", "   "),
                (false, false) => ("├─ ", "│  "),
            };
            let under = format!("{before}{under}");
            let x = under.chars().count();
            for (index, row) in wrapped(&self.names[node], width.saturating_sub(x).max(2))
                .iter()
                .enumerate()
            {
                let left = if index == 0 {
                    format!("{before}{line}")
                } else {
                    under.clone()
                };
                page.put(0, y, &left, Part::Line);
                if children.is_empty() {
                    page.put(x, y, row, tone);
                } else {
                    page.bold(x, y, row, tone);
                }
                y += 1;
            }
            for (index, child) in children.iter().enumerate().rev() {
                let tone = self.tone(node, index, tone);
                waiting.push((*child, tone, under.clone(), index + 1 == children.len()));
            }
        }
    }
}

/// The text of a node, out of the brackets that give its shape.
fn name_of(raw: &str) -> String {
    for (open, close) in SHAPES {
        let Some(start) = raw.find(open) else {
            continue;
        };
        let id = &raw[..start];
        if id.contains(char::is_whitespace) || !raw.ends_with(close) {
            continue;
        }
        let end = raw.len() - close.len();
        if start + open.len() <= end {
            return text(&raw[start + open.len()..end]);
        }
    }
    text(raw)
}
