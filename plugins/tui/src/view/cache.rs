//! The transcript's rows, cached unit by unit.
//!
//! A unit is laid out when a draw first reads its rows, so a first frame, a new
//! width, and a new verbosity cost what a window costs, not what the transcript
//! does. A small transcript is laid out whole, and a unit still arriving is laid
//! out as it arrives. Reading the syntax of its code is what costs most, so a
//! unit is coloured only when a window shows it.
//!
//! A unit's rows are kept until its blocks change, or something it reads does. In a long
//! transcript they are also let go of once the view that follows the newest row is far
//! below them: rows take many times the memory of the words in them.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use super::scroll::UNLAID;
use super::*;
use crate::since::Since;

mod front;
pub(crate) use front::Moved;

/// A transcript of up to this many units is laid out whole, which keeps its row
/// numbers exact and costs about a millisecond.
/// A test of the windowed path needs more units than this.
#[derive(Clone, Copy)]
struct Whole(usize);

impl Default for Whole {
    fn default() -> Self {
        Self(128)
    }
}

/// How many rows above the first one shown are kept, for a reader who scrolls up a little.
pub(super) const KEPT_ABOVE: usize = 2_000;

/// Where the count of arrived rows starts, high enough that taking units away
/// never reaches zero. Only differences in it are read.
const ARRIVED_FROM: usize = 1 << 40;

/// Everything but the blocks themselves that rows are drawn from.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Settings {
    pub(super) width: usize,
    pub(super) ink: Ink,
    pub(super) commands: CommandLevel,
    /// The rows a running command or thought may take.
    pub(super) live: usize,
    /// The thoughts and the folded work that are open.
    pub(super) open: Arc<Opened>,
    pub(super) transcript: TranscriptVerbosity,
    pub(super) busy: bool,
    pub(super) turn_start: usize,
    /// Whether turn and duration clocks are withheld for the visible question.
    pub(super) hide_timers: bool,
    pub(super) thinking: ThinkingVerbosity,
    /// The unit that begins what came while the person was in another window.
    pub(super) since: Option<Since>,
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
/// Anything else its rows depend on has to be here, or they are served stale;
/// `view/journey.rs` holds the cache to a fresh render.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Key {
    unit: Unit,
    commands: Option<CommandLevel>,
    live: Option<usize>,
    /// How many of its thoughts are open. One that opens is touched too.
    expanded: usize,
    hide_timers: bool,
    /// Whether it follows a command, which closes the gap between two.
    after_tool: bool,
    /// Whether the unit before this one is the end of a turn, which stands further off.
    after_turn: bool,
    /// Whether the thought above its answer is told by the group before it.
    suppress_thought: bool,
    group: Option<Group>,
    /// What stands above it when it is the first of what is new.
    since: Option<Since>,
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
    fn new(blocks: BlocksRef<'_>, layout: &[Unit], index: usize, settings: &Settings) -> Self {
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
                        } | Block::Report { .. }
                    )
            });
        let group = match unit {
            Unit::Block(_) => None,
            Unit::Group { start, end } => Some(Group {
                normal: group_normal_start(blocks, settings.busy, settings.turn_start, unit),
                opened: settings.open.has(Spot::Group(start)),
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
                            if *end == at && !settings.open.has(Spot::Group(*start))
                    )
                    && blocks.get(at).and_then(carried_thought).is_some()
            }
            Unit::Group { .. } => false,
        };
        Self {
            unit,
            commands: tool.then_some(settings.commands),
            live: (tool || range(unit, blocks).any(thinks)).then_some(settings.live),
            expanded: settings.open.replies_in(unit.start()..unit.end()),
            hide_timers: clock && settings.hide_timers,
            after_tool: settings.commands == CommandLevel::Description
                && blocks.get(unit.start()).is_some_and(listed_command)
                && after_tool(blocks, layout, index, settings),
            after_turn: index
                .checked_sub(1)
                .and_then(|before| blocks.get(layout[before].start()))
                .is_some_and(|block| matches!(block, Block::Turn(_))),
            suppress_thought,
            group,
            since: settings.since.filter(|since| since.block == unit.start()),
        }
    }
}

/// The cells that what an opened group holds stands further in by.
const INDENT: usize = 2;

/// The rows of one item: from its first one to the one after its last. The gap above it is
/// none of its rows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Stop {
    pub(super) item: Spot,
    pub(super) from: usize,
    pub(super) to: usize,
    /// Where the words of a reply begin, with the gap between them and its thought. They
    /// have nothing to open. It is `to` for anything else.
    pub(super) words: usize,
}

/// The rows of one unit, and the items that the cursor stops at in them.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(super) struct Laid {
    lines: Vec<Line<'static>>,
    pub(super) stops: Vec<Stop>,
}

impl Laid {
    /// What the row `row` is of, for a click.
    pub(super) fn hit(&self, row: usize) -> Option<Hit> {
        let on = |stop: &&Stop| (stop.from..stop.to).contains(&row);
        let stop = self.stops.iter().find(on)?;
        Some(match row < stop.words {
            true => Hit::Item(stop.item),
            false => Hit::Words(stop.item),
        })
    }
}

impl std::ops::Deref for Laid {
    type Target = [Line<'static>];

    fn deref(&self) -> &Self::Target {
        &self.lines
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
struct Job<'a> {
    key: Key,
    settings: &'a Settings,
    coloured: bool,
}

/// One unit, laid out.
struct Built {
    rows: Laid,
    arrived: usize,
}

/// The rows of the unit `job` names.
///
/// Coloured or not, they are the same rows of the same words: a unit is measured
/// before it is coloured, and a difference would move the scroll position.
fn build(blocks: BlocksRef<'_>, job: Job<'_>, changed: Changed<'_>, state: States<'_>) -> Built {
    let Job {
        key,
        settings,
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
    let mut lines = Vec::new();
    let mut stops = Vec::new();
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
    // What a group holds is told from what comes after it by standing further in.
    let indent = match key.group {
        Some(group) if group.opened => INDENT.min(settings.width.saturating_sub(gutter() + 1)),
        _ => 0,
    };
    let mut draw = |lines: &mut Vec<Line<'static>>,
                    at: usize,
                    after_tool: bool,
                    expanded: bool,
                    suppress: bool| {
        let mut scratch = MarkdownCache::default();
        let cache = match caches.as_deref_mut() {
            Some(caches) => &mut caches[at - first],
            None => &mut scratch,
        };
        let showing = Showing {
            width: settings.width - indent,
            ink,
            commands: settings.commands,
            live: settings.live,
            expanded,
            suppress_thought: suppress,
            hide_timers: settings.hide_timers,
            thinking: settings.thinking,
        };
        let (arrived, _) = spaced(
            lines,
            &blocks[at],
            after_tool,
            showing,
            &mut streams[at - first],
            cache,
        );
        let words = match &blocks[at] {
            // Words that rendered to nothing still have the row of the mark.
            Block::Reply { text, .. } if !text.trim().is_empty() => cache.height().max(1),
            _ => 0,
        };
        (arrived, words)
    };
    let arrived = match (unit, key.group) {
        (Unit::Group { start, end }, Some(group)) => {
            let has_summary = summary.is_some();
            if let Some(text) = &summary {
                lines.push(Line::default());
                let text = one_line(text, settings.width.saturating_sub(gutter()));
                stops.push(Stop {
                    item: Spot::Group(start),
                    from: lines.len(),
                    to: lines.len() + 1,
                    words: lines.len() + 1,
                });
                lines.push(heading(&text, None, settings.width, ink));
            }
            let render_start = if group.opened { start } else { group.normal };
            let mut arrived = 0;
            for at in blocks.numbers(start..end) {
                if at < render_start {
                    // A folded member draws no rows, but what arrived in it
                    // still counts, so the count is kept until it changes.
                    let cached = (!changed.block(at)).then(|| folded[at - first]).flatten();
                    arrived += cached.unwrap_or_else(|| {
                        let mut hidden = Vec::new();
                        let rows = draw(&mut hidden, at, false, false, false).0;
                        folded[at - first] = Some(rows);
                        rows
                    });
                    continue;
                }
                let after = if has_summary && at == render_start {
                    false
                } else if at == start {
                    key.after_tool
                } else {
                    let before = blocks.number_before(at).and_then(|at| blocks.get(at));
                    before.is_some_and(listed_command)
                };
                let expanded = group.opened && settings.open.has(Spot::Block(at));
                let from = lines.len();
                let (rows, words) = draw(&mut lines, at, after, expanded, false);
                arrived += rows;
                for line in lines[from..]
                    .iter_mut()
                    .filter(|line| !line.spans.is_empty())
                {
                    if indent > 0 {
                        line.spans.insert(0, Span::raw(" ".repeat(indent)));
                    }
                }
                stops.extend(stop(blocks, at, &lines, from, words));
                folded[at - first] = None;
            }
            arrived
        }
        _ => {
            let expanded = key.expanded > 0;
            let (arrived, words) = draw(
                &mut lines,
                first,
                key.after_tool,
                expanded,
                key.suppress_thought,
            );
            folded[0] = None;
            stops.extend(stop(blocks, first, &lines, 0, words));
            arrived
        }
    };
    let mut above = Vec::new();
    if !lines.is_empty() {
        if key.after_turn {
            above.push(Line::default());
        }
        if let Some(since) = key.since {
            above.push(Line::default());
            above.push(since_row(since, settings.width, ink));
            // A command in a list has no gap of its own.
            if gap(&lines) == 0 {
                above.push(Line::default());
            }
        }
    }
    for stop in &mut stops {
        stop.from += above.len();
        stop.to += above.len();
        stop.words += above.len();
    }
    lines.splice(0..0, above);
    Built {
        rows: Laid { lines, stops },
        arrived,
    }
}

/// The label of what is new, in the middle of a rule.
fn since_row(since: Since, width: usize, ink: Ink) -> Line<'static> {
    let label = since.label();
    let room = width.saturating_sub(label.len() + 2);
    let rule = |cells| Span::styled("─".repeat(cells), ink.chrome.faint);
    Line::from(vec![
        rule(room / 2),
        Span::styled(format!(" {label} "), ink.dim),
        rule(room - room / 2),
    ])
}

/// The rows from `from` on as an item, which the block at `at` drew. The line that ends a
/// turn is none, as there is nothing to do with it. The last `words` rows are what a reply
/// says.
fn stop(
    blocks: BlocksRef<'_>,
    at: usize,
    lines: &[Line<'static>],
    from: usize,
    words: usize,
) -> Option<Stop> {
    let from = from + gap(&lines[from..]);
    let to = lines.len();
    let words = match words {
        0 => to,
        // The row over them is the gap under the thought, when there is one.
        _ => to.saturating_sub(words + 1).max(from),
    };
    (from < to && !matches!(blocks.get(at), Some(Block::Turn(_)))).then_some(Stop {
        item: Spot::Block(at),
        from,
        to,
        words,
    })
}

/// Whether a unit is still arriving, and so is coloured as it is built. The
/// newest reply counts: one that failed mid-stream can still gain words.
fn arriving(blocks: BlocksRef<'_>, unit: Unit, newest_reply: Option<usize>) -> bool {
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
fn colourable(blocks: BlocksRef<'_>, unit: Unit) -> bool {
    range(unit, blocks).any(|block| matches!(block, Block::Reply { .. } | Block::Output(_)))
}

/// What a unit's colourable rows were laid out from, so rows that froze can be
/// coloured later only from the same words.
fn fingerprint(blocks: BlocksRef<'_>, unit: Unit) -> Option<u64> {
    let mut hasher = DefaultHasher::new();
    for block in blocks.slice(unit.start()..unit.end())? {
        std::mem::discriminant(block).hash(&mut hasher);
        match block {
            Block::Reply {
                text,
                reasoning,
                thought,
                thinking,
                running,
            } => (text, reasoning, thought, thinking, running).hash(&mut hasher),
            Block::Output(text) => text.hash(&mut hasher),
            Block::Turn(ended) => {
                (ended.cost, ended.lines, ended.took, &ended.routed).hash(&mut hasher)
            }
            _ => {}
        }
    }
    Some(hasher.finish())
}

/// The last block a unit drew, which the gap under it is decided by.
fn last_shown(blocks: BlocksRef<'_>, settings: &Settings, unit: Unit) -> Option<usize> {
    match unit {
        Unit::Block(at) => Some(at),
        Unit::Group { start, end } => {
            let normal = group_normal_start(blocks, settings.busy, settings.turn_start, unit);
            let shows_member = settings.open.has(Spot::Group(start)) || normal < end;
            shows_member.then(|| blocks.number_before(end)).flatten()
        }
    }
}

/// Whether the block at `at` draws any rows of its own, told without laying it
/// out: this is asked on every frame.
/// It mirrors what `reply_lines` draws, so change the two together.
pub(crate) fn draws(blocks: BlocksRef<'_>, at: usize, expanded: bool) -> bool {
    match blocks.get(at) {
        None => false,
        // The words, the thought row, or the reasoning opened under it.
        Some(Block::Reply {
            text,
            reasoning,
            running,
            thought,
            thinking,
            ..
        }) => {
            !text.trim().is_empty()
                || (*running && *thinking)
                || thought.is_some_and(|wait| wait >= THOUGHT_FLOOR)
                || (expanded && !reasoning.trim().is_empty())
        }
        Some(Block::Output(text)) => !text.trim().is_empty(),
        Some(_) => true,
    }
}

/// Whether the nearest unit above `index` that draws anything ends on a command,
/// which closes the gap between two.
fn after_tool(blocks: BlocksRef<'_>, layout: &[Unit], index: usize, settings: &Settings) -> bool {
    for &unit in layout[..index].iter().rev() {
        let shown = match unit {
            Unit::Block(at) => draws(blocks, at, settings.open.has(Spot::Block(at))),
            Unit::Group { start, end } => {
                let opened = settings.open.has(Spot::Group(start));
                let open = |at| opened && settings.open.has(Spot::Block(at));
                (start..end).any(|at| draws(blocks, at, open(at)))
            }
        };
        if shown {
            let last = last_shown(blocks, settings, unit).and_then(|at| blocks.get(at));
            return last.is_some_and(listed_command);
        }
    }
    false
}

/// The transcript's rendered rows, kept while the reader scrolls away from them.
///
/// Rebuilding from the live blocks would let a streaming turn reflow what the
/// reader is looking at, which is the one thing freezing the viewport is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub(super) width: usize,
    /// The rows of each unit, none for one not laid out when it froze.
    blocks: Vec<Arc<Laid>>,
    laid: Vec<bool>,
    /// What each unit is built from, should the reader reach it.
    keys: Vec<Key>,
    /// The rows the transcript had arrived in when it was frozen.
    pub(super) arrived: usize,
    settings: Settings,
    /// For a unit that froze uncoloured, what it was laid out from.
    pending: Vec<Option<u64>>,
}

impl Snapshot {
    pub(super) fn units(&self) -> usize {
        self.keys.len()
    }

    /// The block the unit starts at, so `Ctrl+O` opens the unit the reader is
    /// looking at even after the live transcript has moved on.
    pub(super) fn start(&self, unit: usize) -> Option<usize> {
        self.keys.get(unit).map(|key| key.unit.start())
    }

    /// Lay out the frozen rows of the block at `at`, which is about to change. A
    /// frozen unit is laid out only when the reader reaches it, and has to show
    /// what it held when the view froze.
    pub(crate) fn preserve(&mut self, blocks: BlocksRef<'_>, at: usize) {
        let index = self.keys.partition_point(|key| key.unit.end() <= at);
        let Some(&key) = self.keys.get(index).filter(|key| key.unit.start() <= at) else {
            return;
        };
        if !self.laid[index] || self.pending[index].is_some() {
            self.blocks[index] = frozen_rows(blocks, key, &self.settings, true);
            self.laid[index] = true;
            self.pending[index] = None;
        }
    }
}

/// The rows of one frozen unit, built from the blocks under what was frozen.
fn frozen_rows(blocks: BlocksRef<'_>, key: Key, settings: &Settings, coloured: bool) -> Arc<Laid> {
    let len = key.unit.end() - key.unit.start();
    let mut streams = Vec::new();
    streams.resize_with(len, ThoughtStream::default);
    let mut folded = vec![None; len];
    let built = build(
        blocks,
        Job {
            key,
            settings,
            coloured,
        },
        Changed::NOTHING,
        States {
            streams: &mut streams,
            caches: None,
            folded: &mut folded,
        },
    );
    Arc::new(built.rows)
}

#[derive(Default)]
pub(crate) struct Rendered {
    /// What the cached rows were drawn with.
    settings: Option<Settings>,
    /// The number of the block that the ones kept for each block begin with.
    start: usize,
    /// What each unit was built from, parallel to `blocks`.
    keys: Vec<Key>,
    /// The rows of each unit, shared with any frozen snapshot rather than cloned.
    pub(super) blocks: Vec<Arc<Laid>>,
    /// Whether each unit has been laid out, parallel to `blocks`.
    laid: Vec<bool>,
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
    /// The rows that have arrived, from [`ARRIVED_FROM`]: what changed or was
    /// appended counts, what was only laid out late does not.
    tally: usize,
    /// Frozen units laid out or coloured since the snapshot was taken, and
    /// whether each has its colours.
    thawed: HashMap<usize, (Arc<Laid>, bool)>,
    /// The limit under which every unit is laid out.
    whole: Whole,
    /// The anchored row of the last draw, when the reader had scrolled away.
    pub(super) anchor: Option<Anchor>,
    /// The first row the last draw settled on, to tell an explicit scroll from
    /// rows moving under the reader.
    pub(super) top: usize,
    /// The rows of the terminal on the last draw, and none before the first.
    pub(super) screen: u16,
    /// The words of the newest reply that are fading in.
    pub(super) fade: super::fade::Fade,
    /// What the field and the dock have pushed up.
    pub(super) lift: super::Lift,
    /// Whether the last draw left a reader where the whole end was in view.
    pub(super) beyond: bool,
}

impl Rendered {
    /// Whether the next frame shows more of the reply, though nothing came.
    pub(crate) fn fades(&self) -> bool {
        self.fade.goes_on()
    }

    /// Keep the rows that the field pushed up where they are as it shrinks again.
    pub(crate) fn stays_up(&mut self) {
        self.lift.rose = 0;
    }

    /// Where the last draw left the view, for [`Rendered::goes_back`].
    pub(crate) fn mark(&self) -> Mark {
        Mark(self.anchor)
    }

    /// Start the next draw where `mark` was. Says which row to ask for.
    pub(crate) fn goes_back(&mut self, mark: Mark) -> usize {
        self.anchor = mark.0;
        // The number has to be the one of the last draw for the anchor to be read, and the
        // first one means the first row there is.
        self.top = self.top.max(1);
        self.top
    }

    /// How many units have been laid out.
    #[cfg(test)]
    pub(super) fn laid_units(&self) -> usize {
        self.laid.iter().filter(|&&laid| laid).count()
    }

    /// Lay out every unit of every transcript, as a reference to compare with.
    #[cfg(test)]
    pub(super) fn lay_out_whole(&mut self) {
        self.whole = Whole(usize::MAX);
    }

    /// The width the rows were laid out at.
    pub(super) fn width(&self) -> usize {
        self.settings.as_ref().map_or(0, |settings| settings.width)
    }

    /// Whether `settings` wrap or fold the rows kept differently, so that they
    /// sit at other row numbers.
    pub(super) fn reflows(&self, settings: &Settings) -> bool {
        self.settings.as_ref().is_some_and(|old| {
            old.width != settings.width
                || old.transcript != settings.transcript
                || old.ink.pictures != settings.ink.pictures
        })
    }

    /// Whether rows drawn with `settings` share nothing with the ones kept.
    pub(super) fn stale(&self, settings: &Settings) -> bool {
        self.settings.as_ref().is_none_or(|old| {
            old.width != settings.width
                || old.ink != settings.ink
                || old.transcript != settings.transcript
                || old.thinking != settings.thinking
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
    ) -> &[Arc<Laid>] {
        let blocks = BlocksRef::from(blocks);
        let layout = units(blocks, TranscriptVerbosity::Full);
        let mut open = Opened::default();
        if let Some(at) = expanded {
            open.set(Spot::Block(at), true);
        }
        let settings = Settings {
            width,
            ink,
            commands,
            live,
            open: Arc::new(open),
            transcript: TranscriptVerbosity::Full,
            busy: false,
            turn_start: 0,
            hide_timers: false,
            thinking: ThinkingVerbosity::Block,
            since: None,
        };
        let changed = Changed {
            from: dirty,
            touched: &[],
        };
        self.lay_out_whole();
        self.frame(blocks, &layout, settings, changed, false);
        &self.blocks
    }

    /// Bring the laid out units up to date, and say how many rows have arrived.
    ///
    /// `counting` is set while a reader is away from the newest row, which is
    /// when a unit appended below has to be laid out to be counted. Rows laid
    /// out afresh start a new count.
    pub(super) fn frame(
        &mut self,
        blocks: BlocksRef<'_>,
        layout: &[Unit],
        settings: Settings,
        changed: Changed<'_>,
        counting: bool,
    ) -> usize {
        // A new width, palette, or verbosity changes every row. Everything else
        // reaches only the units that read it.
        let afresh = self.stale(&settings);
        if afresh {
            *self = Self {
                whole: self.whole,
                ..Self::default()
            };
        }
        self.settings = Some(settings.clone());
        self.number(blocks);
        let newest_reply = blocks.rposition(|block| matches!(block, Block::Reply { .. }));
        // A transcript that lost a unit keeps nothing past the new end.
        for &gone in self.arrived.iter().skip(layout.len()) {
            self.tally = self.tally.wrapping_sub(gone);
        }
        let kept = self.keys.len().min(layout.len());
        self.keys.truncate(kept);
        self.blocks.truncate(kept);
        self.laid.truncate(kept);
        self.coloured.truncate(kept);
        self.arrived.truncate(kept);
        // Nothing above the reader's row is laid out ahead of being read, or the
        // rows between would be numbered differently than at the last draw.
        let floor = self.anchor.map_or(0, |anchor| {
            layout.partition_point(|unit| unit.start() < anchor.block)
        });
        for (index, &unit) in layout.iter().enumerate() {
            let key = Key::new(blocks, layout, index, &settings);
            let new = index >= kept;
            let dirty = new || self.keys[index] != key || changed.unit(unit);
            if new {
                self.keys.push(key);
                self.blocks.push(Arc::default());
                self.laid.push(false);
                self.coloured.push(false);
                self.arrived.push(0);
            } else if dirty {
                self.keys[index] = key;
            }
            // Units rebuilt from nothing have not just arrived.
            // A unit still arriving is counted against what it held, so while
            // counting it is laid out wherever it is.
            let eager = (new && counting && !afresh)
                || ((counting || index >= floor) && arriving(blocks, unit, newest_reply))
                || (index >= floor && (layout.len() <= self.whole.0 || index + 1 == layout.len()));
            if (dirty && self.laid[index]) || (!self.laid[index] && eager) {
                let coloured = arriving(blocks, unit, newest_reply) || !colourable(blocks, unit);
                // A unit that was there and never laid out has no earlier count
                // to take the new one against.
                let counted = new || self.laid[index];
                let before = self.arrived[index];
                self.place(blocks, index, coloured, changed);
                if counted {
                    self.tally = self
                        .tally
                        .wrapping_add(self.arrived[index])
                        .wrapping_sub(before);
                }
            }
        }
        self.move_clocks(blocks, layout);
        ARRIVED_FROM.wrapping_add(self.tally)
    }

    /// Hold what is kept for each block for these `blocks`, counted from their first.
    fn number(&mut self, blocks: BlocksRef<'_>) {
        self.start = blocks.start();
        let count = blocks.span();
        self.streams.resize_with(count, ThoughtStream::default);
        self.caches.resize_with(count, MarkdownCache::default);
        self.folded.resize(count, None);
    }

    /// Build the unit at `index` of the layout and keep it.
    fn place(&mut self, blocks: BlocksRef<'_>, index: usize, coloured: bool, changed: Changed<'_>) {
        let Some(settings) = &self.settings else {
            return;
        };
        let key = self.keys[index];
        let of = key.unit.start() - self.start..key.unit.end() - self.start;
        let built = build(
            blocks,
            Job {
                key,
                settings,
                coloured,
            },
            changed,
            States {
                streams: &mut self.streams[of.clone()],
                // An uncoloured layout must not take the place of the coloured
                // prose a block may already have parsed.
                caches: coloured.then(|| &mut self.caches[of.clone()]),
                folded: &mut self.folded[of],
            },
        );
        self.blocks[index] = Arc::new(built.rows);
        self.laid[index] = true;
        self.coloured[index] = coloured;
        self.arrived[index] = built.arrived;
    }

    /// The rows the unit at `index` is numbered as.
    pub(super) fn height(&self, index: usize) -> usize {
        match self.laid[index] {
            true => self.blocks[index].len(),
            false => UNLAID,
        }
    }

    /// The rows the unit at `index` takes, laying it out if it has not been.
    /// That renumbers the rows under it, so find a position before measuring above it.
    pub(super) fn measure(&mut self, blocks: BlocksRef<'_>, index: usize) -> usize {
        if !self.laid[index] {
            let coloured = !colourable(blocks, self.keys[index].unit);
            self.place(blocks, index, coloured, Changed::NOTHING);
        }
        self.blocks[index].len()
    }

    pub(super) fn is_laid(&self, index: usize) -> bool {
        self.laid.get(index).copied().unwrap_or(false)
    }

    /// Let go of the rows far above the unit at `top`, where the view starts, which follows
    /// the newest row. They are laid out again when a reader comes there.
    ///
    /// That numbers the rows under them differently.
    pub(super) fn let_go(&mut self, blocks: BlocksRef<'_>, top: usize) {
        self.thawed.clear();
        if self.keys.len() <= self.whole.0 {
            return;
        }
        let newest_reply = blocks.rposition(|block| matches!(block, Block::Reply { .. }));
        let mut above = 0;
        for index in (0..top.min(self.keys.len())).rev() {
            if !self.laid[index] {
                continue;
            }
            above += self.blocks[index].len();
            let unit = self.keys[index].unit;
            // One that is arriving is laid out by every draw.
            if above <= KEPT_ABOVE || arriving(blocks, unit, newest_reply) {
                continue;
            }
            self.blocks[index] = Arc::default();
            self.laid[index] = false;
            self.coloured[index] = false;
            let of = unit.start() - self.start..unit.end() - self.start;
            self.streams[of.clone()].fill_with(ThoughtStream::default);
            self.caches[of].fill_with(MarkdownCache::default);
        }
    }

    /// Put the time on every streaming thought's heading.
    ///
    /// A clock moving is not a reason to rebuild its unit. The heading is one
    /// row the view already has, so the number on it is patched in place.
    fn move_clocks(&mut self, blocks: BlocksRef<'_>, layout: &[Unit]) {
        let Some(settings) = self.settings.as_ref().filter(|settings| {
            // The one row of a thought has no clock on it.
            !settings.hide_timers && settings.thinking == ThinkingVerbosity::Block
        }) else {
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
            let opened =
                matches!(unit, Unit::Group { start, .. } if settings.open.has(Spot::Group(start)));
            let Some(rows) = self.blocks.get_mut(index) else {
                continue;
            };
            let headings = Arc::make_mut(rows).lines.iter_mut().filter(|row| {
                row.spans
                    .iter()
                    .any(|span| span.content.contains("Thinking…"))
            });
            for (row, thought) in headings.zip(running) {
                let indent = row.spans.first().filter(|_| opened).cloned();
                let taken = indent.as_ref().map_or(0, Span::width);
                *row = heading(
                    "Thinking…",
                    Some(elapsed(thought.as_millis() as u64)),
                    settings.width - taken,
                    settings.ink,
                );
                row.spans.splice(0..0, indent);
            }
        }
    }

    /// The rows of a live unit a window shows, coloured if they were not yet.
    pub(super) fn shown(&mut self, blocks: BlocksRef<'_>, index: usize) -> Arc<Laid> {
        if !self.laid[index] || !self.coloured[index] {
            self.place(blocks, index, true, Changed::NOTHING);
        }
        Arc::clone(&self.blocks[index])
    }

    /// Freeze the rows as they stand.
    pub(super) fn freeze(
        &mut self,
        blocks: BlocksRef<'_>,
        width: usize,
        arrived: usize,
    ) -> Option<Snapshot> {
        let settings = self.settings.clone()?;
        self.thawed.clear();
        let pending = self
            .keys
            .iter()
            .enumerate()
            .map(|(index, key)| {
                (self.laid[index] && !self.coloured[index])
                    .then(|| fingerprint(blocks, key.unit))
                    .flatten()
            })
            .collect();
        Some(Snapshot {
            width,
            blocks: self.blocks.clone(),
            laid: self.laid.clone(),
            keys: self.keys.clone(),
            arrived,
            settings,
            pending,
        })
    }

    /// The rows a frozen unit is numbered as.
    pub(super) fn frozen_height(&self, snapshot: &Snapshot, index: usize) -> usize {
        match self.thawed.get(&index) {
            Some((rows, _)) => rows.len(),
            None if snapshot.laid[index] => snapshot.blocks[index].len(),
            None => UNLAID,
        }
    }

    /// The rows of a frozen unit, with their colours when a window shows them.
    ///
    /// Rows laid out before the freeze are coloured from the live blocks only if
    /// those still hold the words they held then. A unit not laid out then is
    /// laid out from the live blocks, which [`Snapshot::preserve`] keeps honest.
    pub(super) fn thawed(
        &mut self,
        snapshot: &Snapshot,
        blocks: BlocksRef<'_>,
        index: usize,
        colour: bool,
    ) -> Arc<Laid> {
        if let Some((rows, coloured)) = self.thawed.get(&index)
            && (*coloured || !colour)
        {
            return Arc::clone(rows);
        }
        let key = snapshot.keys[index];
        let unit = key.unit;
        let coloured = if snapshot.laid[index] {
            let changed = |frozen| fingerprint(blocks, unit) != Some(frozen);
            if !colour || snapshot.pending[index].is_none_or(changed) {
                return Arc::clone(&snapshot.blocks[index]);
            }
            true
        } else {
            colour || !colourable(blocks, unit)
        };
        let rows = frozen_rows(blocks, key, &snapshot.settings, coloured);
        self.thawed.insert(index, (Arc::clone(&rows), coloured));
        rows
    }
}

/// The blocks one unit draws, in order.
pub(super) fn range(unit: Unit, blocks: BlocksRef<'_>) -> impl Iterator<Item = &Block> {
    let end = unit.end().min(blocks.end());
    blocks.slice(unit.start()..end).unwrap_or_default().iter()
}
