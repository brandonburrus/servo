//! Going to one event of the log, such as what a search found.
//!
//! A block does not know which event it is of, so [`Said`] keeps that for the events that a
//! search looks through. An event that is not loaded yet is paged up to first, as the first
//! message is.

use super::*;
use crate::words::Words;

/// Which block holds what an event said, by the number of the event, oldest first.
#[derive(Debug, Default)]
pub(super) struct Said(Vec<(u64, usize)>);

impl Said {
    fn add(&mut self, seq: u64, block: usize) {
        self.0.push((seq, block));
    }

    /// Put what `older` has in front, whose blocks begin at `start` here.
    pub(super) fn put_in_front(&mut self, older: Self, start: usize) {
        let older = older.0.into_iter().map(|(seq, at)| (seq, at + start));
        self.0.splice(0..0, older);
    }

    /// The block at `at` is gone, so the ones after it moved up.
    pub(super) fn shift(&mut self, at: usize) {
        self.0.retain_mut(|(_, block)| {
            let stays = *block != at;
            if *block > at {
                *block -= 1;
            }
            stays
        });
    }

    /// The block of the event `seq`, or of the last one before it.
    fn block(&self, seq: u64) -> Option<usize> {
        let after = self.0.partition_point(|(of, _)| *of <= seq);
        self.0.get(after.checked_sub(1)?).map(|(_, block)| *block)
    }
}

/// The event that the view goes to, and the words to mark there.
#[derive(Debug)]
pub(super) struct Aim {
    seq: u64,
    words: Words,
    /// Whether the view has been there, so that it is the person's to move.
    reached: bool,
}

/// An [`Aim`] whose event is loaded, for a draw.
#[derive(Clone, Copy)]
pub(crate) struct Aimed<'a> {
    pub(crate) block: usize,
    pub(crate) words: &'a Words,
    /// Whether the view has to go there now.
    pub(crate) go: bool,
}

/// Whether a search looks through `payload`. A reply that only calls tools says nothing.
fn is_said(payload: &EventPayload) -> bool {
    match payload {
        EventPayload::UserMessage { .. }
        | EventPayload::ToolStarted { .. }
        | EventPayload::ShellStarted { .. } => true,
        EventPayload::ModelResponse { blocks, .. } => blocks
            .iter()
            .any(|block| matches!(block, AssistantBlock::Text(text) if !text.text.is_empty())),
        _ => false,
    }
}

impl Conversation {
    /// Fold one event in.
    pub(crate) fn event(&mut self, event: Event) -> bool {
        let seq = event.seq().filter(|_| is_said(&event.payload));
        let reply = matches!(event.payload, EventPayload::ModelResponse { .. });
        let from = self.blocks.end();
        let changed = self.folds(event);
        let Some(seq) = seq else {
            return changed;
        };
        let is_reply = |block: &Block| matches!(block, Block::Reply { .. });
        // A reply and a call that were seen being written have their block already.
        let block = match reply {
            true => self.blocks.rposition(is_reply),
            false => self.blocks.last().map(|_| self.blocks.end() - 1),
        };
        let new = (from..self.blocks.end()).find(|&at| !reply || is_reply(&self.blocks[at]));
        if let Some(block) = new.or(block) {
            self.said.add(seq, block);
        }
        changed
    }
}

impl App {
    /// Go to the event `seq` once it is loaded, and mark `words` where it is shown.
    pub(crate) fn aim_at(&mut self, seq: u64, words: Words) {
        self.resume();
        // What could not be loaded before is tried again.
        self.scrolls(true);
        self.aim = Some(Aim {
            seq,
            words,
            reached: false,
        });
        self.nears_aim();
    }

    /// Whether the event that the view goes to is in an older page.
    pub(super) fn aims_older(&self) -> bool {
        let aim = self.aim.as_ref().filter(|aim| !aim.reached);
        aim.is_some_and(|aim| self.older.is_some_and(|first| first > aim.seq))
    }

    /// The event that the view goes to, once it is loaded.
    pub(crate) fn aimed(&self) -> Option<Aimed<'_>> {
        if let Some(found) = self.found() {
            return Some(found);
        }
        let aim = self.aim.as_ref()?;
        if self.aims_older() {
            return None;
        }
        Some(Aimed {
            block: self.said.block(aim.seq)?,
            words: &aim.words,
            go: !aim.reached,
        })
    }

    /// Open the group that hides the command that the view goes to.
    pub(crate) fn nears_aim(&mut self) {
        let Some(at) = self
            .aimed()
            .filter(|aimed| aimed.go)
            .map(|aimed| aimed.block)
        else {
            return;
        };
        let start = group_start_at(self.blocks.all(), self.transcript, at);
        let groups = units(self.blocks.all(), self.transcript);
        let hidden = groups
            .iter()
            .any(|unit| matches!(unit, Unit::Group { start: group, .. } if *group == start));
        if hidden && !self.open.has(Spot::Group(start)) {
            self.touch(start);
            Arc::make_mut(&mut self.open).set(Spot::Group(start), true);
        }
    }

    /// A draw took the view where it was to go.
    pub(super) fn reaches_aim(&mut self) {
        if let Some(aim) = self.aim.as_mut().filter(|aim| !aim.reached) {
            aim.reached = true;
            self.flashes(crate::flash::Lit::Match);
        }
    }

    /// The person moves the view on their own, so it goes nowhere by itself any more.
    pub(super) fn gives_up_aim(&mut self) {
        self.aim.take_if(|aim| !aim.reached);
    }
}

#[cfg(test)]
mod tests;
