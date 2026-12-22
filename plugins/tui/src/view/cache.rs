//! The transcript's rows, cached unit by unit.
//!
//! Every unit is laid out, because the view says how many rows are above it and
//! scrolls by rows. Reading the syntax of the code in them is what costs, so a
//! unit is laid out without it and coloured when a window first shows it. Only
//! a unit that is still arriving is coloured as it is built.
//!
//! A unit's rows are kept until its blocks change, or something it reads does.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use super::*;

/// Everything but the blocks themselves that rows are drawn from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Settings {
    pub(super) width: usize,
    pub(super) ink: Ink,
    pub(super) commands: CommandLevel,
    /// The rows a running command or thought may take.
    pub(super) live: usize,
    pub(super) expanded: Option<usize>,
    pub(super) transcript: TranscriptVerbosity,
    pub(super) expanded_group: Option<usize>,
    pub(super) busy: bool,
    pub(super) turn_start: usize,
    /// Whether turn and duration clocks are withheld for the visible question.
    pub(super) hide_timers: bool,
}

/// The blocks that changed since the rows were last built.
#[derive(Clone, Copy)]
pub(super) struct Changed<'a> {
    /// Every block from here on, which is what a block coming or going does.
    pub(super) from: usize,
    /// Blocks that changed where they stand.
    pub(super) touched: &'a [usize],
}

impl Changed<'_> {
    const NOTHING: Changed<'static> = Changed {
        from: usize::MAX,
        touched: &[],
    };

    fn block(self, at: usize) -> bool {
        at >= self.from || self.touched.contains(&at)
    }

    fn unit(self, unit: Unit) -> bool {
        unit.end() > self.from
            || self
                .touched
                .iter()
                .any(|&at| unit.start() <= at && at < unit.end())
    }
}

/// What one unit's rows were built from, besides what its blocks hold.
///
/// A unit names only what it reads, so a change that does not reach it leaves
/// its rows standing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Key {
    unit: Unit,
    commands: Option<CommandLevel>,
    live: Option<usize>,
    expanded: Option<usize>,
    hide_timers: bool,
    /// Whether it follows a command, which closes the gap between two.
    after_tool: bool,
    /// Whether the thought above its answer is told by the group before it.
    suppress_thought: bool,
    group: Option<Group>,
}

/// What a group draws besides its members.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Group {
    /// The first member drawn rather than folded into the summary.
    normal: usize,
    opened: bool,
    /// The thought of the answer after it, which its summary counts.
    carried: Option<Duration>,
}

impl Key {
    fn new(
        blocks: &[Block],
        layout: &[Unit],
        index: usize,
        settings: &Settings,
        previous: Option<usize>,
    ) -> Self {
        let unit = layout[index];
        let thinks = |block: &Block| {
            matches!(
                block,
                Block::Reply {
                    running: true,
                    thinking: true,
                    ..
                }
            )
        };
        let tool = range(unit, blocks).any(|block| matches!(block, Block::Tool(_)));
        let clock = tool
            || matches!(unit, Unit::Group { .. })
            || range(unit, blocks).any(|block| {
                thinks(block)
                    || matches!(
                        block,
                        Block::Reply {
                            thought: Some(_),
                            ..
                        }
                    )
            });
        let group = match unit {
            Unit::Block(_) => None,
            Unit::Group { start, end } => Some(Group {
                normal: group_normal_start(blocks, settings.busy, settings.turn_start, unit),
                opened: settings.expanded_group == Some(start),
                carried: blocks.get(end).and_then(carried_thought),
            }),
        };
        // A closed thought on the prose that answers a work group folds into
        // that group's summary, so the reply does not repeat the same
        // `Thought for` line beneath it.
        let suppress_thought = match unit {
            Unit::Block(at) => {
                settings.transcript == TranscriptVerbosity::Condensed
                    && matches!(
                        index.checked_sub(1).and_then(|before| layout.get(before)),
                        Some(Unit::Group { start, end })
                            if *end == at && settings.expanded_group != Some(*start)
                    )
                    && carried_thought(&blocks[at]).is_some()
            }
            Unit::Group { .. } => false,
        };
        Self {
            unit,
            commands: tool.then_some(settings.commands),
            live: (tool || range(unit, blocks).any(thinks)).then_some(settings.live),
            expanded: settings
                .expanded
                .filter(|&at| unit.start() <= at && at < unit.end()),
            hide_timers: clock && settings.hide_timers,
            after_tool: settings.commands == CommandLevel::Description
                && matches!(previous.and_then(|at| blocks.get(at)), Some(Block::Tool(_))),
            suppress_thought,
            group,
        }
    }
}

/// The state a unit's blocks keep between builds, the first entry of each being
/// the unit's first block.
struct States<'a> {
    streams: &'a mut [ThoughtStream],
    /// The parsed prose of each block, or none to lay it out from nothing.
    caches: Option<&'a mut [MarkdownCache]>,
    folded: &'a mut [Option<usize>],
}

/// Which unit to lay out, under what, and whether to read its code.
#[derive(Clone, Copy)]
struct Job {
    key: Key,
    settings: Settings,
    previous: Option<usize>,
    coloured: bool,
}

/// One unit, laid out.
struct Built {
    rows: Vec<Line<'static>>,
    arrived: usize,
}

/// The rows of the unit `job` names.
fn build(blocks: &[Block], job: Job, changed: Changed<'_>, state: States<'_>) -> Built {
    let Job {
        key,
        settings,
        previous,
        coloured,
    } = job;
    let mut ink = settings.ink;
    ink.chrome.unhighlighted = !coloured;
    let States {
        streams,
        mut caches,
        folded,
    } = state;
    let unit = key.unit;
    let first = unit.start();
    let previous = previous.and_then(|at| blocks.get(at));
    let mut lines = Vec::new();
    let summary = key
        .group
        .filter(|group| group.normal > first)
        .and_then(|_| {
            group_summary_text(
                blocks,
                settings.busy,
                settings.turn_start,
                unit,
                settings.hide_timers,
            )
        });
    let mut draw = |lines: &mut Vec<Line<'static>>,
                    at: usize,
                    after: Option<&Block>,
                    expanded: bool,
                    suppress: bool| {
        let mut scratch = MarkdownCache::default();
        let cache = match caches.as_deref_mut() {
            Some(caches) => &mut caches[at - first],
            None => &mut scratch,
        };
        spaced(
            lines,
            &blocks[at],
            after,
            settings.width,
            ink,
            settings.commands,
            settings.live,
            expanded,
            suppress,
            settings.hide_timers,
            &mut streams[at - first],
            cache,
        )
    };
    let arrived = match (unit, key.group) {
        (Unit::Group { start, end }, Some(group)) => {
            let has_summary = summary.is_some();
            if let Some(text) = &summary {
                lines.push(Line::default());
                lines.push(heading(text, None, settings.width, ink));
            }
            let render_start = if group.opened { start } else { group.normal };
            let mut arrived = 0;
            for at in start..end {
                if at < render_start {
                    // A folded member draws no rows, but what arrived in it
                    // still counts, so the count is kept until it changes.
                    let cached = (!changed.block(at)).then(|| folded[at - first]).flatten();
                    arrived += cached.unwrap_or_else(|| {
                        let mut hidden = Vec::new();
                        let rows = draw(&mut hidden, at, None, false, false).0;
                        folded[at - first] = Some(rows);
                        rows
                    });
                    continue;
                }
                let after = if has_summary && at == render_start {
                    None
                } else if at == start {
                    previous
                } else {
                    Some(&blocks[at - 1])
                };
                arrived += draw(&mut lines, at, after, false, false).0;
                folded[at - first] = None;
            }
            arrived
        }
        _ => {
            let expanded = key.expanded == Some(first);
            let arrived = draw(&mut lines, first, previous, expanded, key.suppress_thought).0;
            folded[0] = None;
            arrived
        }
    };
    Built {
        rows: lines,
        arrived,
    }
}

/// Whether a unit is still arriving, and so is coloured as it is built. The
/// newest reply counts: one that failed mid-stream can still gain words.
fn arriving(blocks: &[Block], unit: Unit, newest_reply: Option<usize>) -> bool {
    newest_reply.is_some_and(|at| unit.start() <= at && at < unit.end())
        || range(unit, blocks).any(|block| match block {
            Block::Reply { running, .. } => *running,
            Block::Tool(tool) => {
                matches!(tool.state, ToolState::Running | ToolState::Composing)
            }
            _ => false,
        })
}

/// Whether any of a unit's rows could be code.
fn colourable(blocks: &[Block], unit: Unit) -> bool {
    range(unit, blocks).any(|block| matches!(block, Block::Reply { .. } | Block::Output(_)))
}

/// What a unit's colourable rows were laid out from, so rows that froze can be
/// coloured later only from the same words.
fn fingerprint(blocks: &[Block], unit: Unit) -> Option<u64> {
    let mut hasher = DefaultHasher::new();
    for block in blocks.get(unit.start()..unit.end())? {
        std::mem::discriminant(block).hash(&mut hasher);
        match block {
            Block::Reply {
                text,
                reasoning,
                thought,
                thinking,
                running,
                reasoning_tokens,
            } => (
                text,
                reasoning,
                thought,
                thinking,
                running,
                reasoning_tokens,
            )
                .hash(&mut hasher),
            Block::Output(text) => text.hash(&mut hasher),
            _ => {}
        }
    }
    Some(hasher.finish())
}

/// The last block a unit drew, which the gap under it is decided by.
fn last_shown(blocks: &[Block], settings: &Settings, unit: Unit) -> Option<usize> {
    match unit {
        Unit::Block(at) => Some(at),
        Unit::Group { start, end } => {
            let normal = group_normal_start(blocks, settings.busy, settings.turn_start, unit);
            let shows_member = settings.expanded_group == Some(start) || normal < end;
            shows_member.then(|| end - 1)
        }
    }
}

/// What a frozen unit is coloured from, should the reader reach it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Pending {
    key: Key,
    previous: Option<usize>,
    fingerprint: u64,
}

/// The transcript's rendered rows, kept while the reader scrolls away from them.
///
/// Rebuilding from the live blocks would let a streaming turn reflow what the
/// reader is looking at, which is the one thing freezing the viewport is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub(super) width: usize,
    pub(super) blocks: Vec<Arc<[Line<'static>]>>,
    expandable: Vec<bool>,
    /// The block index each drawn unit starts at, so `Ctrl+O` opens the unit the
    /// reader is looking at even after the live transcript has moved on.
    pub(super) starts: Vec<usize>,
    /// The first row of each unit in `blocks`, parallel to `blocks`.
    pub(super) offsets: Vec<usize>,
    /// Total rows across every unit, without the trailing blank row.
    rows: usize,
    /// The rows the transcript had arrived in when it was frozen.
    pub(super) arrived: usize,
    settings: Settings,
    /// The units that froze uncoloured, parallel to `blocks`.
    pending: Vec<Option<Pending>>,
}

impl Snapshot {
    pub(super) fn total(&self) -> usize {
        self.rows + 1
    }

    pub(super) fn opens(&self, at: usize) -> bool {
        self.expandable.get(at).copied().unwrap_or(false)
    }
}

#[derive(Default)]
pub(crate) struct Rendered {
    /// What the cached rows were drawn with.
    settings: Option<Settings>,
    /// What each unit was built from, parallel to `blocks`.
    keys: Vec<Key>,
    /// The rows of each unit, shared with any frozen snapshot rather than cloned.
    pub(super) blocks: Vec<Arc<[Line<'static>]>>,
    /// The block each unit was laid out under, parallel to `blocks`.
    previous: Vec<Option<usize>>,
    /// Whether each unit's code has its colours, parallel to `blocks`.
    coloured: Vec<bool>,
    /// The rows each unit has arrived in, parallel to `blocks`.
    ///
    /// A block can keep arriving after its drawn rows stop growing: a thought
    /// folds when the answer starts, and a capped command or output replaces its
    /// oldest row with the newest one. Counting these rather than the rows on
    /// screen is what keeps the unseen count moving in both cases.
    arrived: Vec<usize>,
    /// The bounded tail of each streaming thought, parallel to the transcript's
    /// blocks rather than to the units that draw them.
    ///
    /// A live thought grows append-only until it stops, so its body layout can
    /// keep the source window it last laid out instead of re-reading and
    /// re-parsing everything the model has thought since the turn began.
    pub(super) streams: Vec<ThoughtStream>,
    /// The stable-prefix markdown cache for each block's coloured prose,
    /// parallel to the transcript's blocks.
    ///
    /// A streaming reply appends to the same source, so only the growing tail is
    /// parsed again; a block whose text is replaced starts over.
    caches: Vec<MarkdownCache>,
    /// How many rows each folded group member has arrived in, parallel to the
    /// transcript's blocks.
    ///
    /// Folded members draw no rows, but their arrival count still keeps the
    /// unseen marker honest. Caching it keeps a live update in the trailing group
    /// from re-rendering the settled history hidden above it.
    pub(super) folded: Vec<Option<usize>>,
    /// The first row of each unit in `blocks`, parallel to `blocks`.
    ///
    /// Keeping the row offsets turns a draw into a lookup of the window instead
    /// of a walk over every unit in the transcript.
    pub(super) starts: Vec<usize>,
    /// Total rows across every unit, without the trailing blank row.
    rows: usize,
    /// Frozen units coloured since the snapshot was taken.
    thawed: HashMap<usize, Arc<[Line<'static>]>>,
    /// The anchored row of the last draw, when the reader had scrolled away.
    pub(super) anchor: Option<Anchor>,
    /// The first row the last draw settled on, to tell an explicit scroll from
    /// rows moving under the reader.
    pub(super) top: usize,
}

impl Rendered {
    /// The width the rows were laid out at.
    pub(super) fn width(&self) -> usize {
        self.settings.map_or(0, |settings| settings.width)
    }

    /// Whether rows drawn with `settings` share nothing with the ones kept.
    pub(super) fn stale(&self, settings: &Settings) -> bool {
        self.settings.is_none_or(|old| {
            old.width != settings.width
                || old.ink != settings.ink
                || old.transcript != settings.transcript
        })
    }

    /// The lines for `blocks` at `width`, with everything from `dirty` on built.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn lines(
        &mut self,
        blocks: &[Block],
        width: usize,
        dirty: usize,
        ink: Ink,
        commands: CommandLevel,
        live: usize,
        expanded: Option<usize>,
    ) -> &[Arc<[Line<'static>]>] {
        let layout = units(blocks, TranscriptVerbosity::Full);
        let settings = Settings {
            width,
            ink,
            commands,
            live,
            expanded,
            transcript: TranscriptVerbosity::Full,
            expanded_group: None,
            busy: false,
            turn_start: 0,
            hide_timers: false,
        };
        let changed = Changed {
            from: dirty,
            touched: &[],
        };
        self.frame(blocks, &layout, settings, changed);
        &self.blocks
    }

    /// Lay out every unit that changed, and say how many rows the transcript
    /// has arrived in and takes.
    pub(super) fn frame(
        &mut self,
        blocks: &[Block],
        layout: &[Unit],
        settings: Settings,
        changed: Changed<'_>,
    ) -> (usize, usize) {
        // A new width, palette, or verbosity changes every row. Everything else
        // reaches only the units that read it.
        if self.stale(&settings) {
            *self = Self::default();
        }
        self.settings = Some(settings);
        self.streams
            .resize_with(blocks.len(), ThoughtStream::default);
        self.caches
            .resize_with(blocks.len(), MarkdownCache::default);
        self.folded.resize(blocks.len(), None);
        let newest_reply = blocks
            .iter()
            .rposition(|block| matches!(block, Block::Reply { .. }));
        let mut previous = None;
        self.starts.clear();
        self.rows = 0;
        for (index, &unit) in layout.iter().enumerate() {
            let key = Key::new(blocks, layout, index, &settings, previous);
            if self.keys.get(index) != Some(&key) || changed.unit(unit) {
                let coloured = arriving(blocks, unit, newest_reply) || !colourable(blocks, unit);
                let job = Job {
                    key,
                    settings,
                    previous,
                    coloured,
                };
                self.place(blocks, index, job, changed);
            }
            if self.arrived[index] > 0 {
                previous =
                    last_shown(blocks, &settings, unit).filter(|_| !self.blocks[index].is_empty());
            }
            self.starts.push(self.rows);
            self.rows += self.blocks[index].len();
        }
        // A transcript that lost a unit keeps nothing past the new end.
        self.keys.truncate(layout.len());
        self.blocks.truncate(layout.len());
        self.previous.truncate(layout.len());
        self.coloured.truncate(layout.len());
        self.arrived.truncate(layout.len());
        self.move_clocks(blocks, layout);
        let arrived = self.arrived.iter().sum::<usize>() + 1;
        (arrived, self.rows + 1)
    }

    /// Build the unit at `index` of the layout and keep it.
    fn place(&mut self, blocks: &[Block], index: usize, job: Job, changed: Changed<'_>) {
        let Job {
            key,
            previous,
            coloured,
            ..
        } = job;
        let of = key.unit.start()..key.unit.end();
        let built = build(
            blocks,
            job,
            changed,
            States {
                streams: &mut self.streams[of.clone()],
                // An uncoloured layout must not take the place of the coloured
                // prose a block may already have parsed.
                caches: coloured.then(|| &mut self.caches[of.clone()]),
                folded: &mut self.folded[of],
            },
        );
        let rows: Arc<[Line<'static>]> = Arc::from(built.rows);
        if index < self.keys.len() {
            self.keys[index] = key;
            self.blocks[index] = rows;
            self.previous[index] = previous;
            self.coloured[index] = coloured;
            self.arrived[index] = built.arrived;
        } else {
            self.keys.push(key);
            self.blocks.push(rows);
            self.previous.push(previous);
            self.coloured.push(coloured);
            self.arrived.push(built.arrived);
        }
    }

    /// Put the time on every streaming thought's heading.
    ///
    /// A clock moving is not a reason to rebuild its unit. The heading is one
    /// row the view already has, so the number on it is patched in place.
    fn move_clocks(&mut self, blocks: &[Block], layout: &[Unit]) {
        let Some(settings) = self.settings.filter(|settings| !settings.hide_timers) else {
            return;
        };
        for (index, &unit) in layout.iter().enumerate() {
            let mut running = range(unit, blocks)
                .filter_map(|block| match block {
                    Block::Reply {
                        running: true,
                        thinking: true,
                        thought,
                        ..
                    } => Some(thought.unwrap_or_default()),
                    _ => None,
                })
                .peekable();
            if running.peek().is_none() {
                continue;
            }
            let Some(rows) = self.blocks.get_mut(index) else {
                continue;
            };
            let headings = Arc::make_mut(rows).iter_mut().filter(|row| {
                row.spans
                    .iter()
                    .any(|span| span.content.contains("Thinking…"))
            });
            for (row, thought) in headings.zip(running) {
                *row = heading(
                    "Thinking…",
                    Some(elapsed(thought.as_millis() as u64)),
                    settings.width,
                    settings.ink,
                );
            }
        }
    }

    /// The rows of a live unit a window shows, coloured if they were not yet.
    pub(super) fn shown(&mut self, blocks: &[Block], index: usize) -> Arc<[Line<'static>]> {
        if !self.coloured[index]
            && let Some(settings) = self.settings
        {
            let job = Job {
                key: self.keys[index],
                settings,
                previous: self.previous[index],
                coloured: true,
            };
            self.place(blocks, index, job, Changed::NOTHING);
        }
        Arc::clone(&self.blocks[index])
    }

    /// Freeze the rows as they stand.
    pub(super) fn freeze(
        &mut self,
        blocks: &[Block],
        expandable: &[bool],
        width: usize,
        arrived: usize,
    ) -> Option<Snapshot> {
        let settings = self.settings?;
        self.thawed.clear();
        let pending = self
            .keys
            .iter()
            .zip(&self.previous)
            .zip(&self.coloured)
            .map(|((&key, &previous), &coloured)| {
                let fingerprint = fingerprint(blocks, key.unit).filter(|_| !coloured)?;
                Some(Pending {
                    key,
                    previous,
                    fingerprint,
                })
            })
            .collect();
        Some(Snapshot {
            width,
            blocks: self.blocks.clone(),
            expandable: expandable.to_vec(),
            starts: self.keys.iter().map(|key| key.unit.start()).collect(),
            offsets: self.starts.clone(),
            rows: self.rows,
            arrived,
            settings,
            pending,
        })
    }

    /// The rows of a frozen unit a window shows, coloured if the words they were
    /// laid out from are still the ones the blocks hold.
    pub(super) fn thawed(
        &mut self,
        snapshot: &Snapshot,
        blocks: &[Block],
        index: usize,
    ) -> Arc<[Line<'static>]> {
        let frozen = Arc::clone(&snapshot.blocks[index]);
        let Some(pending) = snapshot.pending[index] else {
            return frozen;
        };
        if let Some(rows) = self.thawed.get(&index) {
            return Arc::clone(rows);
        }
        let unit = pending.key.unit;
        if fingerprint(blocks, unit) != Some(pending.fingerprint) {
            return frozen;
        }
        let len = unit.end() - unit.start();
        let mut streams = Vec::new();
        streams.resize_with(len, ThoughtStream::default);
        let mut folded = vec![None; len];
        let job = Job {
            key: pending.key,
            settings: snapshot.settings,
            previous: pending.previous,
            coloured: true,
        };
        let built = build(
            blocks,
            job,
            Changed::NOTHING,
            States {
                streams: &mut streams,
                caches: None,
                folded: &mut folded,
            },
        );
        let rows: Arc<[Line<'static>]> = Arc::from(built.rows);
        self.thawed.insert(index, Arc::clone(&rows));
        rows
    }
}

/// The blocks one unit draws, in order.
fn range(unit: Unit, blocks: &[Block]) -> impl Iterator<Item = &Block> {
    let (start, end) = (unit.start(), unit.end());
    blocks[..end.min(blocks.len())]
        .iter()
        .skip(start)
        .take(end.saturating_sub(start))
}
