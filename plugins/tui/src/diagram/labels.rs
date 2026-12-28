//! Diagrams that are laid out by `vt-mermaid` though it does not know their kind: they
//! are written as a kind that it knows.
//!
//! Each text goes in as a run of a private-use letter of its own and comes back out of
//! the drawing as the text. So nothing in a text can mean something in the other kind,
//! a text of several tones stays one label, and a text that got lost is seen.

use std::collections::{HashMap, HashSet};

use unicode_width::UnicodeWidthStr;
use vt_mermaid::Role;

use super::outline::Cell;
use super::page::wrapped;
use super::{Part, Piece};

/// The columns a label is broken at. The renderer breaks its own at 30.
const COLUMNS: usize = 28;

/// The first of the letters that stand for a text, and how many there are.
const FIRST: u32 = 0xE000;
const LETTERS: usize = 6400;

/// One row of a text: what it says, in the tones it says it in.
type Row = Vec<(String, Part)>;

#[derive(Default)]
pub(super) struct Labels {
    rows: Vec<Row>,
    /// The tone of the node that a row is in, where its shape does not say it.
    nodes: HashMap<char, Part>,
    /// The rows that are the name of a node, and take its tone.
    names: HashSet<char>,
}

impl Labels {
    /// The label for `text` in the tone of `part`, a run for each row it takes.
    pub(super) fn text(&mut self, text: &str, part: Part) -> Vec<String> {
        wrapped(text, COLUMNS)
            .into_iter()
            .map(|row| self.row(vec![(row, part)]))
            .collect()
    }

    /// The run for one row.
    pub(super) fn row(&mut self, row: Row) -> String {
        let columns: usize = row.iter().map(|(text, _)| text.width()).sum();
        let letter = letter(self.rows.len());
        self.rows.push(row);
        String::from(letter).repeat(columns.max(1))
    }

    /// Say that the node with the label `run` has a tone of its own.
    pub(super) fn node(&mut self, run: &str, part: Part) {
        self.nodes
            .extend(run.chars().next().map(|letter| (letter, part)));
    }

    /// Say that `runs` are the name of their node.
    pub(super) fn names(&mut self, runs: &[String]) {
        self.names
            .extend(runs.iter().filter_map(|run| run.chars().next()));
    }

    /// The drawing of `source`, which these labels were written into.
    pub(super) fn draw(
        &self,
        source: &str,
        title: Option<&str>,
        width: usize,
    ) -> Option<Vec<Vec<Piece>>> {
        if self.rows.len() > LETTERS {
            return None;
        }
        let mut rows = super::laid_out(source, width, Some(self))?;
        if let Some(title) = title.filter(|title| !title.is_empty()) {
            let mut page = super::page::Page::new();
            page.title(Some(title));
            let mut head = page.within(width)?;
            head.push(Vec::new());
            head.append(&mut rows);
            return Some(head);
        }
        Some(rows)
    }

    /// The tone of the node that `cell` is part of, when it has one of its own.
    pub(super) fn node_of(&self, cell: &Cell) -> Option<Part> {
        self.nodes.get(&cell.glyph()).copied()
    }

    /// Put the texts back in place of their runs. `None` when one is not whole.
    pub(super) fn restore(&self, grid: &mut [Vec<Cell>]) -> Option<()> {
        let mut left: Vec<bool> = vec![true; self.rows.len()];
        for row in grid {
            let mut x = 0;
            while x < row.len() {
                let glyph = row[x].glyph();
                let Some(index) = index_of(glyph).filter(|index| *index < self.rows.len()) else {
                    x += 1;
                    continue;
                };
                let run = row[x..]
                    .iter()
                    .take_while(|cell| cell.glyph() == glyph)
                    .count();
                let columns: usize = self.rows[index].iter().map(|(text, _)| text.width()).sum();
                if run != columns.max(1) {
                    return None;
                }
                let mut page = super::page::Page::new();
                let mut at = 0;
                for (text, part) in &self.rows[index] {
                    at = page.put(at, 0, text, *part);
                }
                let mut cells = page.into_row();
                cells.resize_with(run, Cell::blank);
                for (cell, new) in row[x..x + run].iter_mut().zip(cells) {
                    let emphasis = cell.emphasis;
                    // The name of a node keeps the tone that its node gave it.
                    let part = if self.names.contains(&glyph) {
                        cell.part
                    } else {
                        new.part
                    };
                    *cell = Cell {
                        role: Role::Label,
                        part,
                        emphasis,
                        ..new
                    };
                }
                left[index] = false;
                x += run;
            }
        }
        (!left.contains(&true)).then_some(())
    }
}

fn letter(index: usize) -> char {
    let place = u32::try_from(index % LETTERS).unwrap_or(0);
    char::from_u32(FIRST + place).unwrap_or('\u{E000}')
}

fn index_of(glyph: char) -> Option<usize> {
    let place = u32::from(glyph).checked_sub(FIRST)?;
    usize::try_from(place).ok().filter(|index| *index < LETTERS)
}
