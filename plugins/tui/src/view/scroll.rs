//! Where a scrolled transcript is, as a unit and a row in it.
//!
//! Only the units a draw reads are laid out, so every move is a walk from a
//! position over its neighbours. The row numbers handed back to the surface
//! count a unit not yet laid out as [`UNLAID`] rows: a page key counts them up
//! and down, and nobody is shown them.
//!
//! Nothing here may need the total number of rows: a long session would lay all of
//! itself out to answer on its first frame.

use std::sync::Arc;

use ratatui::text::Line;

use super::{Anchor, BlocksRef, Rendered, Snapshot, Unit};
use crate::words::Words;

/// The rows a unit not yet laid out is numbered as: more than any unit takes, so
/// a page key counting up from below one never stops short of it.
pub(super) const UNLAID: usize = 1 << 24;

/// A row of the transcript: a unit and a row within it. The row past the last
/// unit is the blank one the transcript ends on.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) struct Pos {
    pub(super) unit: usize,
    pub(super) row: usize,
}

/// The rows a draw reads from: the live ones, or the ones frozen when the reader
/// scrolled away.
pub(super) struct Sheet<'a> {
    pub(super) rendered: &'a mut Rendered,
    pub(super) blocks: BlocksRef<'a>,
    pub(super) layout: &'a [Unit],
    pub(super) kept: Option<&'a Snapshot>,
    /// Whether the marker above the rows is there even over the first of them.
    pub(super) marked: bool,
}

impl Sheet<'_> {
    /// How many units there are.
    pub(super) fn len(&self) -> usize {
        self.kept.map_or(self.layout.len(), Snapshot::units)
    }

    /// The block the unit at `unit` starts at.
    pub(super) fn start(&self, unit: usize) -> Option<usize> {
        match self.kept {
            Some(snapshot) => snapshot.start(unit),
            None => self.layout.get(unit).map(|unit| unit.start()),
        }
    }

    /// The rows `unit` is numbered as.
    fn height(&self, unit: usize) -> usize {
        match self.kept {
            Some(snapshot) => self.rendered.frozen_height(snapshot, unit),
            None => self.rendered.height(unit),
        }
    }

    /// The rows `unit` takes, laying it out if it has not been.
    fn measure(&mut self, unit: usize) -> usize {
        match self.kept {
            Some(snapshot) => self
                .rendered
                .thawed(snapshot, self.blocks, unit, false)
                .len(),
            None => self.rendered.measure(self.blocks, unit),
        }
    }

    /// The rows of `unit`, coloured, for a window that shows them.
    pub(super) fn shown(&mut self, unit: usize) -> Arc<[Line<'static>]> {
        match self.kept {
            Some(snapshot) => self.rendered.thawed(snapshot, self.blocks, unit, true),
            None => self.rendered.shown(self.blocks, unit),
        }
    }

    /// The blank row the transcript ends on.
    pub(super) fn end(&self) -> Pos {
        Pos {
            unit: self.len(),
            row: 0,
        }
    }

    /// The first row of the transcript.
    pub(super) fn first(&mut self) -> Pos {
        self.forward(Pos { unit: 0, row: 0 }, 0)
    }

    /// `rows` further down than `from`, stopping at the end.
    pub(super) fn forward(&mut self, from: Pos, rows: usize) -> Pos {
        let Pos { mut unit, row } = from;
        let mut rows = row.saturating_add(rows);
        while unit < self.len() {
            let height = self.measure(unit);
            if rows < height {
                return Pos { unit, row: rows };
            }
            rows -= height;
            unit += 1;
        }
        self.end()
    }

    /// `rows` further up than `from`, or none where the transcript has fewer.
    fn above(&mut self, from: Pos, mut rows: usize) -> Option<Pos> {
        let mut at = from;
        while rows > at.row {
            let (unit, height) = (0..at.unit)
                .rev()
                .map(|unit| (unit, self.measure(unit)))
                .find(|&(_, height)| height > 0)?;
            rows -= at.row;
            at = Pos { unit, row: height };
        }
        at.row -= rows;
        Some(at)
    }

    /// `rows` further up than `from`, stopping at the first row.
    pub(super) fn back(&mut self, from: Pos, rows: usize) -> Pos {
        self.above(from, rows).unwrap_or_else(|| self.first())
    }

    /// Whether the transcript has rows above `at`.
    pub(super) fn has_above(&mut self, at: Pos) -> bool {
        self.reaches(at, 1)
    }

    /// Whether the transcript has as many as `rows` above `at`.
    pub(super) fn reaches(&mut self, at: Pos, rows: usize) -> bool {
        self.above(at, rows).is_some()
    }

    /// The first row of a window `height` tall that ends where the transcript
    /// does, giving one row to the marker above it.
    pub(super) fn bottom(&mut self, height: usize) -> Pos {
        let end = self.end();
        let room = height.saturating_sub(usize::from(self.marked));
        if !self.reaches(end, room) {
            return self.first();
        }
        self.back(end, height.saturating_sub(2))
    }

    /// The position `row` numbers.
    pub(super) fn at_row(&mut self, row: usize) -> Pos {
        let mut before = 0;
        for unit in 0..self.len() {
            let numbered = self.height(unit);
            if row >= before + numbered {
                before += numbered;
                continue;
            }
            // A number near the far end of a unit not laid out was counted back
            // from the rows under it, and rows that grew above moved it here.
            if numbered == UNLAID && row - before >= UNLAID / 2 {
                let end = Pos {
                    unit: unit + 1,
                    row: 0,
                };
                return self.back(end, before + numbered - row);
            }
            let height = self.measure(unit);
            if row < before + height {
                return Pos {
                    unit,
                    row: row - before,
                };
            }
            before += height;
        }
        self.end()
    }

    /// The number of the row at `at`.
    pub(super) fn row_of(&self, at: Pos) -> usize {
        (0..at.unit).map(|unit| self.height(unit)).sum::<usize>() + at.row
    }

    /// The rows from `from` down to `to`.
    pub(super) fn rows_between(&mut self, from: Pos, to: Pos) -> usize {
        let above: usize = (from.unit..to.unit).map(|unit| self.measure(unit)).sum();
        (above + to.row).saturating_sub(from.row)
    }

    /// The row an anchor names, clamped to the rows its unit has now.
    pub(super) fn resolve(&mut self, anchor: Anchor) -> Option<Pos> {
        // The last unit starting at or before the block: the unit itself, or the
        // group it has since joined.
        let (mut low, mut high) = (0, self.len());
        while low < high {
            let middle = low.midpoint(high);
            if self.start(middle)? <= anchor.block {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        let unit = low.checked_sub(1)?;
        let last = self.measure(unit).saturating_sub(1);
        Some(self.forward(
            Pos {
                unit,
                row: anchor.row.min(last),
            },
            0,
        ))
    }

    /// Where a view starts that has the first row of the block `block` with one of `words`
    /// about `rows` below its top.
    pub(super) fn around(&mut self, block: usize, words: &Words, rows: usize) -> Pos {
        let Some(unit) = self.resolve(Anchor { block, row: 0 }) else {
            return self.end();
        };
        let has_one = |line: &Line<'_>| {
            let text: String = line.spans.iter().map(|span| &*span.content).collect();
            !words.places(&text).is_empty()
        };
        // Words that a line break parts are in no row.
        let row = self.shown(unit.unit).iter().position(has_one);
        let at = Pos {
            row: row.unwrap_or(unit.row),
            ..unit
        };
        self.back(at, rows)
    }

    /// The anchor naming the row at `at`, unless it is the trailing blank one.
    pub(super) fn anchor(&self, at: Pos) -> Option<Anchor> {
        Some(Anchor {
            block: self.start(at.unit)?,
            row: at.row,
        })
    }

    /// Where a reader away from the newest row is: on the row they were reading,
    /// or as many rows from it as they have scrolled since the last draw.
    ///
    /// `scroll` is the row number the surface asks for and `last` the one the
    /// last draw settled on. `by_anchor` says row numbers from that draw may no
    /// longer name what they did, so a scroll is counted from the anchor: the
    /// rows were laid out afresh, or are frozen ones, where a unit laid out
    /// since renumbers the rows under it.
    pub(super) fn scrolled(
        &mut self,
        scroll: usize,
        last: usize,
        anchor: Option<Anchor>,
        by_anchor: bool,
    ) -> Pos {
        if scroll == 0 {
            return self.first();
        }
        let from = anchor
            .filter(|_| by_anchor || scroll == last)
            .and_then(|anchor| self.resolve(anchor))
            .unwrap_or_else(|| self.at_row(last));
        match scroll.checked_sub(last) {
            Some(down) => self.forward(from, down),
            None => self.back(from, last - scroll),
        }
    }
}
