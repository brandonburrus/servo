//! Older units, put in front of the ones that are drawn.
//!
//! The rows a person reads stay where they are. The older units are not laid out until
//! somebody reads them, and each row under them is numbered higher by what they count for.

use std::iter::repeat_with;

use super::*;
use crate::app::group_start_at;

/// How many rows the first unit that was there, and all under it, moved down by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Moved {
    /// In the live transcript.
    pub(crate) live: isize,
    /// In the one that is shown, which is another when it is frozen.
    pub(crate) shown: isize,
}

/// What went in front of the first unit that was there.
#[derive(Clone, Copy)]
struct Front {
    units: usize,
    /// How many rows that unit grew by. A group that began before it goes on in it, and
    /// the group before a reply takes the row of its thought.
    grown: isize,
    /// The block the unit starts at now.
    start: usize,
}

impl Front {
    fn moved(self) -> isize {
        (self.units * UNLAID).cast_signed() + self.grown
    }
}

/// Put `count` new ones in front.
fn in_front<T>(list: &mut Vec<T>, count: usize, new: impl FnMut() -> T) {
    list.splice(0..0, repeat_with(new).take(count));
}

impl Settings {
    /// The same when the unit that began at `seam` begins at `start`.
    fn joined(self, seam: usize, start: usize) -> Self {
        let opened = |at| if at == seam { start } else { at };
        Self {
            expanded_group: self.expanded_group.map(opened),
            ..self
        }
    }
}

impl Rendered {
    /// Take in the `blocks` that went in front of the one numbered `seam`, in the live
    /// transcript and in the one that is `frozen`.
    pub(crate) fn put_in_front(
        &mut self,
        blocks: BlocksRef<'_>,
        seam: usize,
        frozen: Option<&mut Snapshot>,
    ) -> Moved {
        // Nothing is drawn yet, so nothing can move.
        let Some(settings) = self.settings else {
            return Moved::default();
        };
        let older = seam - blocks.start();
        in_front(&mut self.streams, older, ThoughtStream::default);
        in_front(&mut self.caches, older, MarkdownCache::default);
        in_front(&mut self.folded, older, || None);
        self.number(blocks);
        let start = group_start_at(blocks, settings.transcript, seam);
        let live = self.live_front(blocks, seam, settings.joined(seam, start));
        let shown = match frozen {
            Some(snapshot) => {
                let front = snapshot.put_in_front(blocks, seam, &mut self.thawed);
                let thawed = std::mem::take(&mut self.thawed).into_iter();
                self.thawed = thawed
                    .map(|(unit, rows)| (unit + front.units, rows))
                    .collect();
                front
            }
            None => live,
        };
        if let Some(anchor) = self.anchor.as_mut().filter(|anchor| anchor.block == seam) {
            anchor.block = shown.start;
            anchor.row = anchor.row.saturating_add_signed(shown.grown);
        }
        self.top = self.top.saturating_add_signed(shown.moved());
        Moved {
            live: live.moved(),
            shown: shown.moved(),
        }
    }

    fn live_front(&mut self, blocks: BlocksRef<'_>, seam: usize, settings: Settings) -> Front {
        self.settings = Some(settings);
        let layout = units(blocks, settings.transcript);
        let count = layout.partition_point(|unit| unit.end() <= seam);
        let key = |index| Key::new(blocks, &layout, index, &settings);
        self.keys.splice(0..0, (0..count).map(key));
        in_front(&mut self.blocks, count, Arc::default);
        in_front(&mut self.laid, count, || false);
        in_front(&mut self.coloured, count, || false);
        in_front(&mut self.arrived, count, || 0);
        if count >= self.keys.len().min(layout.len()) {
            return Front {
                units: count,
                grown: 0,
                start: seam,
            };
        }
        let before = self.height(count);
        let first = key(count);
        if self.keys[count] != first {
            self.keys[count] = first;
            if self.laid[count] {
                // Built here and not by the next frame, which would count what the unit
                // took in of the page as rows that arrived.
                self.place(blocks, count, self.coloured[count], Changed::NOTHING);
            }
        }
        Front {
            units: count,
            grown: self.height(count).cast_signed() - before.cast_signed(),
            start: first.unit.start(),
        }
    }
}

/// The rows of a unit laid out since the transcript froze, and whether they are coloured.
type Thawed = (Arc<[Line<'static>]>, bool);

impl Snapshot {
    /// Take in the `blocks` that went in front of the one numbered `seam`, which the first
    /// frozen unit starts at.
    fn put_in_front(
        &mut self,
        blocks: BlocksRef<'_>,
        seam: usize,
        thawed: &mut HashMap<usize, Thawed>,
    ) -> Front {
        let shown = thawed.get(&0).cloned().or_else(|| {
            let laid = self.laid.first().is_some_and(|&laid| laid);
            laid.then(|| (Arc::clone(&self.blocks[0]), self.pending[0].is_none()))
        });
        let joined = self.joined(blocks, shown.as_ref());
        let joins = joined.is_some();
        let layout = joined.unwrap_or_else(|| units(blocks.before(seam), self.settings.transcript));
        let count = layout.len() - usize::from(joins);
        let start = if joins { layout[count].start() } else { seam };
        self.settings = self.settings.joined(seam, start);
        let settings = self.settings;
        let mut grown = 0;
        if joins {
            self.keys[0] = Key::new(blocks, &layout, count, &settings);
            if let Some((before, _)) = shown {
                let rows = frozen_rows(blocks, self.keys[0], settings, true);
                grown = rows.len().cast_signed() - before.len().cast_signed();
                self.blocks[0] = rows;
                self.laid[0] = true;
                self.pending[0] = None;
                thawed.remove(&0);
            }
        }
        let opens = |unit| {
            unit_expandable(
                blocks,
                settings.busy,
                settings.turn_start,
                settings.transcript,
                settings.expanded_group,
                unit,
            )
        };
        let key = |index| Key::new(blocks, &layout, index, &settings);
        self.keys.splice(0..0, (0..count).map(key));
        self.expandable
            .splice(0..0, layout[..count].iter().copied().map(opens));
        in_front(&mut self.blocks, count, Arc::default);
        in_front(&mut self.laid, count, || false);
        in_front(&mut self.pending, count, || None);
        Front {
            units: count,
            grown,
            start,
        }
    }

    /// The units up to the first frozen one when that one goes on from the `blocks` before
    /// it. None when it has to stay as it froze, because its blocks no longer hold what is
    /// `shown` of it.
    fn joined(&self, blocks: BlocksRef<'_>, shown: Option<&Thawed>) -> Option<Vec<Unit>> {
        let first = self.keys.first()?;
        let layout = units(blocks.before(first.unit.end()), self.settings.transcript);
        let last = layout.last()?;
        let whole = last.start() <= first.unit.start() && last.end() == first.unit.end();
        let same = shown.is_none_or(|(rows, coloured)| {
            frozen_rows(blocks, *first, self.settings, *coloured) == *rows
        });
        (whole && same).then_some(layout)
    }
}
