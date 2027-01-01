//! The committed events of a session, of which only the newest are held in memory.
//!
//! A long session has far more events than anything reads: a surface shows the newest page,
//! and asks for an older one when a person scrolls there. The log on disk has every one of
//! them, so what is held of an old event is where its line ends, the slot it was broadcast
//! in, and whether a page can start at it. The event itself is read back when it is asked
//! for.
//!
//! What is read is given after the lock on the record is let go: a [`Span`] says which
//! events were asked for, and [`Span::read`] goes to the disk for the old ones.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_plugin_sdk::{Event, EventPayload};

use super::{PAGE_BYTES, asks_anew, opens_work};
use crate::durable::open_regular;
use crate::store::{Outline, StoreError, each_outline, parse_event};

/// How much of the log the events held in memory cover at least, in bytes.
const HOT_BYTES: u64 = 1024 * 1024;

/// How many events are held in memory at least, however long they are.
const HOT_EVENTS: usize = 64;

/// How many events are committed between two looks at what can be let go of.
const LOOK_EVERY: usize = 128;

/// Whether a page can start at an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Starts {
    /// Nothing before it is still open.
    Work,
    /// It is the first request of a round, so every call before it has its result.
    Round,
    Nothing,
}

impl Starts {
    pub(super) fn of(payload: &EventPayload) -> Self {
        if opens_work(payload) {
            Self::Work
        } else if asks_anew(payload) {
            Self::Round
        } else {
            Self::Nothing
        }
    }

    /// The same, from what the record of the event says of itself. A test holds the two to
    /// each other.
    fn of_record(record: &Outline<'_>) -> Self {
        match &*record.kind {
            "user.message" | "outside.message" if !record.steered => Self::Work,
            "developer.message" | "shell.started" => Self::Work,
            "model.request" if record.attempt == Some(1) => Self::Round,
            _ => Self::Nothing,
        }
    }
}

/// A committed event and the slot it was broadcast in, or `0` for one a resumed
/// log already held before this fanout existed.
pub(super) struct Recorded {
    pub(super) at: u64,
    pub(super) event: Arc<Event>,
}

/// What is kept of an event that only the log holds. Its `seq` is one more than its index.
struct Old {
    at: u64,
    starts: Starts,
}

/// The committed events, in the order of the log.
#[derive(Default)]
pub(super) struct History {
    /// The oldest events, which are read from the log.
    old: Vec<Old>,
    /// The events after those.
    held: VecDeque<Recorded>,
    /// Where the line of each event ends in the log, as far as it was looked through.
    ends: Vec<u64>,
    /// How many events were committed since the last look.
    unlooked: usize,
}

/// Some events of a [`History`], to be read once its lock is let go.
#[derive(Default)]
pub(super) struct Span {
    old: Option<LogSpan>,
    held: Vec<Arc<Event>>,
    /// Whether there are events before these.
    pub(super) more: bool,
}

/// Events that follow each other in a log.
pub(crate) struct LogSpan {
    path: PathBuf,
    /// The bytes of the log its lines are in.
    from: u64,
    to: u64,
    first_seq: u64,
    count: usize,
}

impl History {
    /// `events`, each of which was never broadcast, and so holds the slot before the first.
    pub(super) fn stored(events: Vec<Event>) -> Self {
        // Not collected, which would keep the memory that `events` had room for: these take
        // a small part of it.
        let mut held = VecDeque::with_capacity(events.len());
        held.extend(events.into_iter().map(|event| Recorded {
            at: 0,
            event: Arc::new(event),
        }));
        Self {
            held,
            ..Self::default()
        }
    }

    /// The events of the log at `path`, none of which is held.
    pub(super) fn of_log(path: &Path) -> Result<Self, StoreError> {
        let mut history = Self::default();
        each_outline(path, |record, _, end| {
            history.ends.push(end);
            history.old.push(Old {
                at: 0,
                starts: Starts::of_record(record),
            });
            Ok(())
        })?;
        Ok(history)
    }

    /// Put `events` ahead of what is here, of which only the newest are kept when `log`
    /// holds the others.
    pub(super) fn restore(&mut self, mut events: Vec<Event>, log: Option<&Path>) {
        let since = std::mem::take(self);
        let whole = events.first().is_some_and(|event| event.seq() == Some(1))
            && events.last().and_then(Event::seq) == Some(events.len() as u64);
        if let Some(log) = log.filter(|_| whole) {
            let _ = self.look_through(log, events.len());
            let through = self.can_go(events.len());
            // Let go of before the others are moved, so that they are never held twice.
            self.old = events
                .drain(..through)
                .map(|event| Old {
                    at: 0,
                    starts: Starts::of(&event.payload),
                })
                .collect();
            self.old.shrink_to_fit();
        }
        self.held = Self::stored(events).held;
        self.held.extend(since.held);
    }

    /// Add an event that was committed now.
    pub(super) fn push(&mut self, recorded: Recorded, log: Option<&Path>) {
        self.held.push_back(recorded);
        self.unlooked += 1;
        if self.unlooked < LOOK_EVERY {
            return;
        }
        self.unlooked = 0;
        if let Some(log) = log {
            self.let_go(log);
        }
    }

    /// Forget the first `count` events, all of which are held, and give the `seq` of the
    /// one that is the first now.
    pub(super) fn forget(&mut self, count: usize) -> Option<u64> {
        if count == 0 || !self.old.is_empty() {
            return None;
        }
        self.held.drain(..count);
        self.held.front().and_then(|recorded| recorded.event.seq())
    }

    /// Hold no more events than are to be held, where the log has the others.
    fn let_go(&mut self, log: &Path) {
        // An index says where in the log an event is only if none is missing before it.
        let first = self.held.front().and_then(|recorded| recorded.event.seq());
        if first != Some(self.old.len() as u64 + 1) || self.position() != self.len() as u64 {
            return;
        }
        // A log that cannot be read keeps the events where they are.
        if self.look_through(log, self.len()).is_err() {
            return;
        }
        let through = self.can_go(self.len());
        if through <= self.old.len() {
            return;
        }
        let going = self.held.drain(..through - self.old.len());
        self.old.extend(going.map(|recorded| Old {
            at: recorded.at,
            starts: Starts::of(&recorded.event.payload),
        }));
        self.held.shrink_to(2 * LOOK_EVERY);
    }

    /// Find where the lines of the first `count` events end, from where the last look
    /// stopped.
    fn look_through(&mut self, log: &Path, count: usize) -> io::Result<()> {
        if self.ends.len() >= count {
            return Ok(());
        }
        let mut file = open_regular(log)?;
        let mut at = self.ends.last().copied().unwrap_or(0);
        file.seek(SeekFrom::Start(at))?;
        let mut log = BufReader::with_capacity(64 * 1024, file);
        while self.ends.len() < count {
            let read = log.fill_buf()?;
            if read.is_empty() {
                break;
            }
            let left = count - self.ends.len();
            let lines = read.iter().enumerate().filter(|(_, byte)| **byte == b'\n');
            let ends = lines.map(|(index, _)| at + index as u64 + 1);
            self.ends.extend(ends.take(left));
            let taken = read.len();
            at += taken as u64;
            log.consume(taken);
        }
        Ok(())
    }

    /// How many of the first `count` events do not have to be held.
    fn can_go(&self, count: usize) -> usize {
        let Some(end) = self.ends.last() else {
            return 0;
        };
        let start = end.saturating_sub(HOT_BYTES);
        self.ends
            .partition_point(|end| *end <= start)
            .min(count.saturating_sub(HOT_EVENTS))
    }

    pub(super) fn len(&self) -> usize {
        self.old.len() + self.held.len()
    }

    /// The `seq` of the last event, or 0 before there is one.
    pub(super) fn position(&self) -> u64 {
        self.held
            .back()
            .and_then(|recorded| recorded.event.seq())
            .unwrap_or(0)
    }

    /// How many events have a `seq` of at most `seq`.
    pub(super) fn up_to(&self, seq: u64) -> usize {
        if seq <= self.old.len() as u64 {
            return seq as usize;
        }
        // Committed sequences only grow, so this is a search rather than a walk.
        self.old.len()
            + self
                .held
                .partition_point(|recorded| recorded.event.seq().is_some_and(|at| at <= seq))
    }

    /// How many events were broadcast in a slot of at most `slot`.
    pub(super) fn up_to_slot(&self, slot: u64) -> usize {
        let old = self.old.partition_point(|old| old.at <= slot);
        if old < self.old.len() {
            return old;
        }
        old + self.held.partition_point(|recorded| recorded.at <= slot)
    }

    /// Whether a page can start at the event at `index`.
    pub(super) fn starts(&self, index: usize) -> Starts {
        match self.old.get(index) {
            Some(old) => old.starts,
            None => Starts::of(&self.held[index - self.old.len()].event.payload),
        }
    }

    /// The events that are held in memory, from the oldest on.
    pub(super) fn held(&self) -> impl Iterator<Item = &Event> {
        self.held.iter().map(|recorded| &*recorded.event)
    }

    /// The payloads that are held in memory, from the newest back.
    pub(super) fn newest(&self) -> impl Iterator<Item = &EventPayload> {
        self.held
            .iter()
            .rev()
            .map(|recorded| &recorded.event.payload)
    }

    /// The events from index `start` to `end`.
    pub(super) fn span(&self, start: usize, end: usize, log: Option<&Path>) -> Span {
        let border = self.old.len();
        let old = log
            .filter(|_| start < border.min(end))
            .map(|path| LogSpan::of(path, &self.ends, start..border.min(end)));
        let held = self
            .held
            .range(start.saturating_sub(border)..end.saturating_sub(border))
            .map(|recorded| Arc::clone(&recorded.event))
            .collect();
        Span {
            old,
            held,
            more: start > 0,
        }
    }

    /// The events from index `start` to `end`, without those so old that a page which ends
    /// at `end` would leave them out for its length.
    pub(super) fn page_span(&self, start: usize, end: usize, log: Option<&Path>) -> Span {
        self.span(self.fits_from(start, end), end, log)
    }

    /// Where from index `start` on the events before `end` that only the log holds begin to
    /// fit in a page.
    pub(super) fn fits_from(&self, start: usize, end: usize) -> usize {
        let old = (start..self.old.len().min(end)).rev();
        let sizes = old.map(|index| (index, self.old_size(index), self.old[index].starts));
        fitting(sizes).unwrap_or(start)
    }

    /// How long the line of the event at `index` is, which only the log holds.
    pub(super) fn old_size(&self, index: usize) -> usize {
        let before = index.checked_sub(1).map_or(0, |before| self.ends[before]);
        usize::try_from(self.ends[index] - before).unwrap_or(usize::MAX)
    }

    /// The events from index `start` to `end`, all of which only the log at `path` holds.
    pub(super) fn stored_span(
        &self,
        start: usize,
        end: usize,
        path: &Path,
    ) -> io::Result<Vec<Event>> {
        if start == end {
            return Ok(Vec::new());
        }
        let events = LogSpan::of(path, &self.ends, start..end).read()?;
        Ok(events
            .into_iter()
            .map(|event| Arc::try_unwrap(event).unwrap_or_else(|event| (*event).clone()))
            .collect())
    }
}

/// Where the newest of `events`, given from the last back as their index, how long each is,
/// and whether a page can start at it, begin to fit in a page: at a turn if one does, else
/// at a round. `None` when all of them fit. The newest round is given whole, however long it
/// is.
pub(super) fn fitting(events: impl Iterator<Item = (usize, usize, Starts)>) -> Option<usize> {
    let mut size = 0_usize;
    let (mut turn, mut round) = (None, None);
    for (at, long, starts) in events {
        size = size.saturating_add(long);
        if size > PAGE_BYTES
            && let Some(start) = turn.or(round)
        {
            return Some(start);
        }
        match starts {
            Starts::Work => turn = Some(at),
            Starts::Round => round = Some(at),
            Starts::Nothing => {}
        }
    }
    None
}

impl Span {
    /// The events, the old ones read from the log.
    ///
    /// A log that can no longer be read, or that says something else than was committed,
    /// leaves out what cannot be read and everything before it, so that what is given has no
    /// hole in it.
    pub(super) fn read(self) -> (Vec<Arc<Event>>, bool) {
        let Some(old) = self.old else {
            return (self.held, self.more);
        };
        let Ok(mut events) = old.read() else {
            return (self.held, true);
        };
        events.extend(self.held);
        (events, self.more)
    }

    /// The same, for a caller that wants them for itself.
    pub(super) fn into_events(self) -> Vec<Event> {
        self.read()
            .0
            .into_iter()
            .map(|event| Arc::try_unwrap(event).unwrap_or_else(|event| (*event).clone()))
            .collect()
    }
}

impl LogSpan {
    /// The events at the indices `range`, of which there is one at least, in the log at `path`,
    /// whose lines have these `ends`.
    pub(crate) fn of(path: &Path, ends: &[u64], range: Range<usize>) -> Self {
        Self {
            path: path.to_path_buf(),
            from: range.start.checked_sub(1).map_or(0, |before| ends[before]),
            to: ends[range.end - 1],
            first_seq: range.start as u64 + 1,
            count: range.len(),
        }
    }

    pub(crate) fn read(&self) -> io::Result<Vec<Arc<Event>>> {
        let mut file = open_regular(&self.path)?;
        file.seek(SeekFrom::Start(self.from))?;
        let mut log = BufReader::with_capacity(64 * 1024, file.take(self.to - self.from));
        let mut events = Vec::with_capacity(self.count);
        let mut line = Vec::new();
        for seq in (self.first_seq..).take(self.count) {
            line.clear();
            log.read_until(b'\n', &mut line)?;
            let event = parse_event(line.strip_suffix(b"\n").unwrap_or(&line))
                .filter(|event| event.seq() == Some(seq))
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not that event"))?;
            events.push(Arc::new(event));
        }
        Ok(events)
    }
}

#[cfg(test)]
mod tests;
