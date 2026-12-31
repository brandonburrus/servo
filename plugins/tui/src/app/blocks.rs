//! The blocks of a transcript, each under a number of its own.
//!
//! A session is read from its newest events back, so blocks go in front of the ones that
//! are there. A place in the list would then name another block. A number does not: the
//! ones that go in front get lower numbers, and everything that names a block goes on
//! naming the same one. One that is taken out takes its number with it: no other block gets
//! it, and what still names it finds nothing.

use std::ops::{Index, IndexMut, Range};

use super::Block;

/// What the first block is numbered while older ones may still come, which is room for
/// more than any session has.
const ROOM: usize = 1 << 40;

/// Every block a surface holds of a session.
#[derive(Default)]
pub(crate) struct Blocks {
    /// The number of the first one.
    start: usize,
    list: Vec<Block>,
    /// The numbers of those that were taken out, lowest first. There are seldom any.
    gone: Vec<usize>,
}

/// Blocks to be read, under the numbers they have.
#[derive(Clone, Copy)]
pub(crate) struct BlocksRef<'a> {
    start: usize,
    list: &'a [Block],
    gone: &'a [usize],
}

impl Blocks {
    /// None yet, with room for older ones in front of those that come.
    pub(crate) fn with_room() -> Self {
        Self {
            start: ROOM,
            ..Self::default()
        }
    }

    pub(crate) fn all(&self) -> BlocksRef<'_> {
        BlocksRef {
            start: self.start,
            list: &self.list,
            gone: &self.gone,
        }
    }

    /// The number of the first block, or of the one that comes first.
    pub(crate) fn start(&self) -> usize {
        self.start
    }

    /// The number the next block gets.
    pub(crate) fn end(&self) -> usize {
        self.all().end()
    }

    pub(crate) fn get(&self, at: usize) -> Option<&Block> {
        self.all().get(at)
    }

    pub(crate) fn get_mut(&mut self, at: usize) -> Option<&mut Block> {
        let place = self.all().place(at)?;
        self.list.get_mut(place)
    }

    pub(crate) fn last(&self) -> Option<&Block> {
        self.list.last()
    }

    /// Whether there is none, though there may have been.
    pub(crate) fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub(crate) fn iter(&self) -> std::slice::Iter<'_, Block> {
        self.list.iter()
    }

    pub(crate) fn numbered_mut(&mut self) -> impl Iterator<Item = (usize, &mut Block)> {
        let Self { start, list, gone } = self;
        numbers(*start, gone, *start).zip(list.iter_mut())
    }

    /// The number of the newest block that `wanted` is true of.
    pub(crate) fn rposition(&self, wanted: impl FnMut(&Block) -> bool) -> Option<usize> {
        self.all().rposition(wanted)
    }

    pub(crate) fn push(&mut self, block: Block) {
        self.list.push(block);
    }

    /// Take the block numbered `at` out, and its number with it.
    pub(crate) fn remove(&mut self, at: usize) -> Option<Block> {
        let place = self.all().place(at)?;
        let gone = self.gone.partition_point(|&number| number < at);
        self.gone.insert(gone, at);
        Some(self.list.remove(place))
    }

    /// Take the block numbered `at` out with all after it.
    pub(crate) fn split_off(&mut self, at: usize) -> Vec<Block> {
        let place = self.all().places_before(at);
        self.gone.retain(|&number| number < at);
        self.list.split_off(place)
    }

    /// Put `older` in front. No block that is there gets another number, and the first of
    /// `older` gets the number that is as far before them as it was before the end of `older`.
    pub(crate) fn put_in_front(&mut self, older: Self) {
        let start = self.start - (older.end() - older.start);
        let gone = older.gone.iter().map(|at| at - older.start + start);
        self.gone.splice(0..0, gone);
        self.list.splice(0..0, older.list);
        self.start = start;
    }
}

/// The numbers from `from` on that are not among those `gone`, where none before `start` is one.
fn numbers(start: usize, gone: &[usize], from: usize) -> impl Iterator<Item = usize> + use<'_> {
    let from = from.max(start);
    let mut gone = gone[gone.partition_point(|&at| at < from)..]
        .iter()
        .peekable();
    (from..).filter(move |at| gone.next_if_eq(&at).is_none())
}

impl<'a> BlocksRef<'a> {
    /// The blocks before the one numbered `end`.
    pub(crate) fn until(self, end: usize) -> Self {
        Self {
            list: &self.list[..self.places_before(end)],
            gone: &self.gone[..self.gone.partition_point(|&at| at < end)],
            ..self
        }
    }

    /// How many blocks have a number before `at`.
    fn places_before(self, at: usize) -> usize {
        let gone = self.gone.partition_point(|&number| number < at);
        at.saturating_sub(self.start + gone).min(self.list.len())
    }

    /// Where the block numbered `at` is in the list.
    fn place(self, at: usize) -> Option<usize> {
        let gone = match self.gone {
            [] => 0,
            gone => gone.binary_search(&at).err()?,
        };
        at.checked_sub(self.start + gone)
            .filter(|&place| place < self.list.len())
    }

    /// Whether there is none, though there may have been.
    pub(crate) fn is_empty(self) -> bool {
        self.list.is_empty()
    }

    /// The numbers of the blocks in `range`, lowest first.
    pub(crate) fn numbers(self, range: Range<usize>) -> impl Iterator<Item = usize> + use<'a> {
        let end = range.end.min(self.end());
        numbers(self.start, self.gone, range.start).take_while(move |&at| at < end)
    }

    /// The number of the last block before the one numbered `at`.
    pub(crate) fn number_before(self, at: usize) -> Option<usize> {
        let mut before = self.start..at.min(self.end());
        before.rfind(|&at| self.place(at).is_some())
    }

    /// The number of the last block.
    pub(crate) fn last_number(self) -> Option<usize> {
        self.number_before(self.end())
    }
}

impl Extend<Block> for Blocks {
    fn extend<T: IntoIterator<Item = Block>>(&mut self, blocks: T) {
        self.list.extend(blocks);
    }
}

impl Index<usize> for Blocks {
    type Output = Block;

    fn index(&self, at: usize) -> &Block {
        self.get(at).expect("the block is there")
    }
}

impl IndexMut<usize> for Blocks {
    fn index_mut(&mut self, at: usize) -> &mut Block {
        self.get_mut(at).expect("the block is there")
    }
}

impl<'a> BlocksRef<'a> {
    /// The number of the first block.
    pub(crate) fn start(self) -> usize {
        self.start
    }

    /// The number after the last one's.
    pub(crate) fn end(self) -> usize {
        self.start + self.list.len() + self.gone.len()
    }

    /// How many numbers there are from the first to the last one, which is no number of any.
    pub(crate) fn span(self) -> usize {
        self.end() - self.start
    }

    pub(crate) fn get(self, at: usize) -> Option<&'a Block> {
        self.list.get(self.place(at)?)
    }

    /// The blocks numbered within `range`, when none of it lies outside of what there is.
    pub(crate) fn slice(self, range: Range<usize>) -> Option<&'a [Block]> {
        if range.start < self.start || range.end > self.end() {
            return None;
        }
        self.list
            .get(self.places_before(range.start)..self.places_before(range.end))
    }

    pub(crate) fn rposition(self, wanted: impl FnMut(&Block) -> bool) -> Option<usize> {
        let place = self.list.iter().rposition(wanted)?;
        // Each number that is gone before it is one more to skip.
        let mut at = self.start + place;
        for &gone in self.gone {
            if gone > at {
                break;
            }
            at += 1;
        }
        Some(at)
    }
}

impl Index<usize> for BlocksRef<'_> {
    type Output = Block;

    fn index(&self, at: usize) -> &Block {
        self.get(at).expect("the block is there")
    }
}

/// What a test builds by hand is read whole, and so counts from zero.
#[cfg(test)]
mod whole {
    use std::ops::{Deref, DerefMut, RangeFrom, RangeFull, RangeTo};

    use super::*;

    impl From<Vec<Block>> for Blocks {
        fn from(list: Vec<Block>) -> Self {
            Self {
                list,
                ..Self::default()
            }
        }
    }

    impl<'a> From<&'a [Block]> for BlocksRef<'a> {
        fn from(list: &'a [Block]) -> Self {
            Self {
                start: 0,
                list,
                gone: &[],
            }
        }
    }

    impl Deref for Blocks {
        type Target = [Block];

        fn deref(&self) -> &[Block] {
            &self.list
        }
    }

    impl DerefMut for Blocks {
        fn deref_mut(&mut self) -> &mut [Block] {
            &mut self.list
        }
    }

    impl<'a> IntoIterator for &'a Blocks {
        type Item = &'a Block;
        type IntoIter = std::slice::Iter<'a, Block>;

        fn into_iter(self) -> Self::IntoIter {
            self.iter()
        }
    }

    macro_rules! slices {
        ($($range:ty),*) => {$(
            impl Index<$range> for Blocks {
                type Output = [Block];

                fn index(&self, range: $range) -> &[Block] {
                    &self.list[range]
                }
            }
        )*};
    }

    slices!(RangeFull, RangeTo<usize>, RangeFrom<usize>);
}

#[cfg(test)]
mod tests;
