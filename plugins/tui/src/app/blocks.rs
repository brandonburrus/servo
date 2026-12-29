//! The blocks of a transcript, each under a number of its own.
//!
//! A session is read from its newest events back, so blocks go in front of the ones that
//! are there. A place in the list would then name another block. A number does not: the
//! ones that go in front get lower numbers, and everything that names a block goes on
//! naming the same one.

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
}

/// Blocks to be read, under the numbers they have.
#[derive(Clone, Copy)]
pub(crate) struct BlocksRef<'a> {
    start: usize,
    list: &'a [Block],
}

impl Blocks {
    /// None yet, with room for older ones in front of those that come.
    pub(crate) fn with_room() -> Self {
        Self {
            start: ROOM,
            list: Vec::new(),
        }
    }

    pub(crate) fn all(&self) -> BlocksRef<'_> {
        BlocksRef {
            start: self.start,
            list: &self.list,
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
        self.list.get_mut(at.checked_sub(self.start)?)
    }

    pub(crate) fn last(&self) -> Option<&Block> {
        self.list.last()
    }

    pub(crate) fn iter(&self) -> std::slice::Iter<'_, Block> {
        self.list.iter()
    }

    pub(crate) fn numbered_mut(&mut self) -> impl Iterator<Item = (usize, &mut Block)> {
        (self.start..).zip(self.list.iter_mut())
    }

    /// The number of the newest block that `wanted` is true of.
    pub(crate) fn rposition(&self, wanted: impl FnMut(&Block) -> bool) -> Option<usize> {
        self.all().rposition(wanted)
    }

    pub(crate) fn push(&mut self, block: Block) {
        self.list.push(block);
    }

    /// Put `block` where the one numbered `at` is, which moves on by one with all after it.
    pub(crate) fn insert(&mut self, at: usize, block: Block) {
        self.list.insert(at - self.start, block);
    }

    /// Take the block numbered `at` out. Those after it move up by one.
    pub(crate) fn remove(&mut self, at: usize) -> Block {
        self.list.remove(at - self.start)
    }

    /// Take the block numbered `at` out with all after it.
    pub(crate) fn split_off(&mut self, at: usize) -> Vec<Block> {
        self.list.split_off(at - self.start)
    }

    /// Put `older` in front. No block that is there gets another number.
    pub(crate) fn put_in_front(&mut self, older: Vec<Block>) {
        self.start -= older.len();
        self.list.splice(0..0, older);
    }
}

impl<'a> BlocksRef<'a> {
    /// The blocks before the one numbered `end`.
    pub(crate) fn until(self, end: usize) -> Self {
        let kept = end.saturating_sub(self.start).min(self.list.len());
        Self {
            list: &self.list[..kept],
            ..self
        }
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
        &self.list[at - self.start]
    }
}

impl IndexMut<usize> for Blocks {
    fn index_mut(&mut self, at: usize) -> &mut Block {
        &mut self.list[at - self.start]
    }
}

impl<'a> BlocksRef<'a> {
    /// The number of the first block.
    pub(crate) fn start(self) -> usize {
        self.start
    }

    /// The number after the last one's.
    pub(crate) fn end(self) -> usize {
        self.start + self.list.len()
    }

    /// How many there are, which is no number of any.
    pub(crate) fn count(self) -> usize {
        self.list.len()
    }

    pub(crate) fn get(self, at: usize) -> Option<&'a Block> {
        self.list.get(at.checked_sub(self.start)?)
    }

    /// The ones before the block numbered `end`.
    pub(crate) fn before(self, end: usize) -> Self {
        let count = end.saturating_sub(self.start).min(self.list.len());
        Self {
            start: self.start,
            list: &self.list[..count],
        }
    }

    /// The blocks numbered `range`, when all of them are there.
    pub(crate) fn slice(self, range: Range<usize>) -> Option<&'a [Block]> {
        let from = range.start.checked_sub(self.start)?;
        self.list.get(from..range.end.checked_sub(self.start)?)
    }

    pub(crate) fn rposition(self, wanted: impl FnMut(&Block) -> bool) -> Option<usize> {
        self.list
            .iter()
            .rposition(wanted)
            .map(|index| self.start + index)
    }
}

impl Index<usize> for BlocksRef<'_> {
    type Output = Block;

    fn index(&self, at: usize) -> &Block {
        &self.list[at - self.start]
    }
}

/// What a test builds by hand is read whole, and so counts from zero.
#[cfg(test)]
mod whole {
    use std::ops::{Deref, DerefMut, RangeFrom, RangeFull, RangeTo};

    use super::*;

    impl From<Vec<Block>> for Blocks {
        fn from(list: Vec<Block>) -> Self {
            Self { start: 0, list }
        }
    }

    impl<'a> From<&'a [Block]> for BlocksRef<'a> {
        fn from(list: &'a [Block]) -> Self {
            Self { start: 0, list }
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
