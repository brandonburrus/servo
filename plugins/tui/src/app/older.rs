//! Older pages of the log, put in front of what is loaded.
//!
//! A page is folded on its own, the way the newest one was, and its blocks go in front.
//! What is loaded goes on from what the page says where the two meet: a command that began
//! in one and ended in the other, an agent and its answer, the turn that runs. A page may
//! begin anywhere, so an event that goes on with something not loaded is not guessed at. It
//! waits for the page that has the start.

use std::collections::BTreeMap;

use servo_agent_plugin_sdk::{AgentInfo, HistoryPage, Message, Moment};

use super::agent_steps::{Heading, SeenAgent, Step};
use super::*;
use crate::view::Moved;

impl Conversation {
    /// Start from `page`, the newest events of the log.
    pub(crate) fn begin(&mut self, page: &HistoryPage) {
        if page.more {
            self.blocks = Blocks::with_room();
            self.older = first(page);
            self.has_log = true;
        }
    }

    /// Take from the session what its agents are called, for those whose start is in an
    /// older page.
    fn knows(&mut self, agents: Vec<AgentInfo>) {
        for agent in &agents {
            let (id, label) = (agent.id.clone(), agent.label.clone());
            self.agent(id, Step::Known { label });
        }
    }

    /// Whether `payload` goes on with something that began before what is loaded.
    pub(super) fn began_before(&self, payload: &EventPayload) -> bool {
        let call = |id: &CallId, wanted: fn(&Tool) -> bool| {
            let of_call = |block: &Block| matches!(block, Block::Tool(tool) if tool.call_id == *id && wanted(tool));
            self.blocks.rposition(of_call).is_some()
        };
        let runs = |tool: &Tool| tool.state == ToolState::Running;
        match payload {
            // One whose arguments could not be read ends without having run.
            EventPayload::ToolFinished { call_id, .. } => {
                !call(call_id, runs) && self.may_be_in_a_call()
            }
            EventPayload::ShellFinished { shell_id, .. } => !call(shell_id, runs),
            EventPayload::CommandInvoked {
                call_id: Some(call_id),
                ..
            } => !call(call_id, |_| true),
            EventPayload::CommandFinished { invocation_id, .. } => {
                !self.nested.contains_key(invocation_id)
            }
            // One that waits for an answer has to be asked, whatever is loaded.
            EventPayload::QuestionRequested { call_id, .. } => {
                self.replaying && !call(call_id, runs)
            }
            EventPayload::PermissionResolved { permission_id, .. } => {
                !self.asked.contains_key(permission_id)
            }
            _ => false,
        }
    }

    /// Whether what is loaded may have begun while a call of the model's ran. Calls run
    /// one after another, so a call that starts or a reply says that the one before is over.
    fn may_be_in_a_call(&self) -> bool {
        let entries = self.canonical.entries().iter();
        let mut replies =
            entries.filter(|entry| matches!(entry.message, Message::Assistant { .. }));
        let mut blocks = self.blocks.iter();
        replies.next().is_none()
            && !blocks.any(|block| matches!(block, Block::Tool(tool) if !tool.person))
    }

    /// Put `page`, which ends right before what is loaded, in front of it.
    fn join(&mut self, page: HistoryPage) {
        let seam = self.blocks.start();
        let mut before = Self::new(self.model.clone());
        before.transcript = self.transcript;
        before.replaying = true;
        before.folder = self.folder.clone();
        before.names = self.names.clone();
        before.machine = self.machine.clone();
        before.costs = self.costs.clone();
        before.older = first(&page).filter(|_| page.more);
        let unplaced = std::mem::take(&mut self.unplaced);
        for event in page.events.into_iter().chain(unplaced) {
            before.event(event);
        }
        // A call that the page breaks off in has its row in what was loaded.
        before.drop_composing();
        self.drop_repeated_failure(before.model_failure.as_deref());
        self.older = before.older;
        self.unplaced = before.unplaced;
        self.usage = self.usage.or(before.usage);
        // The turn that the page breaks off in may end in what was loaded.
        if let Some(turn) = &before.turn {
            let of_it = |block: &Block| matches!(block, Block::Turn(ended) if ended.id == *turn);
            if let Some(at) = self.blocks.rposition(of_it)
                && let Some(Block::Turn(ended)) = self.blocks.get_mut(at)
            {
                ended.began(before.turn_began);
                ended
                    .messages
                    .splice(0..0, std::mem::take(&mut before.heard));
                ended.costs(&self.costs);
                if let Some(mut routed) = before.routed.take() {
                    routed.merge(ended.routed.take().unwrap_or_default());
                    routed.say(&self.names);
                    ended.routed = Some(routed);
                }
                self.touch(at);
            }
        }
        // The page counts its blocks from zero.
        let start = seam - before.blocks.end();
        if self.turn_start < seam && (before.turn.is_some() || before.last.is_some()) {
            // No turn began or ended in what was loaded, so it is all of the one the page
            // ends in, or of none.
            self.turn_start = start + before.turn_start;
            self.heard.splice(0..0, before.heard);
            if let Some(mut routed) = before.routed {
                routed.merge(self.routed.take().unwrap_or_default());
                self.routed = Some(routed);
            }
            self.turn = before.turn;
            self.turn_since = before.turn_since;
            self.turn_began = before.turn_began;
            self.log_end = before.log_end;
        }
        self.last = self.last.or(before.last);
        for (id, counted) in before.nested {
            self.nested.entry(id).or_insert(counted);
        }
        for (id, asked) in before.asked {
            self.asked.entry(id).or_insert(asked);
        }
        self.blocks.put_in_front(before.blocks);
        self.said.put_in_front(before.said, start);
        self.join_agents(before.agents, start);
        // A group that began in the page goes by where it begins now.
        let all = self.blocks.all();
        let group = |at| group_start_at(all, self.transcript, at);
        let start = group(seam);
        Arc::make_mut(&mut self.open).joined(seam, start);
        let joined = |item| match item {
            Spot::Group(at) => Spot::Group(group(at)),
            item => item,
        };
        self.newest = self.newest.map(joined);
        self.cursor = self.cursor.map(joined);
    }

    /// Take the session's own record that the turn failed off the start of what was loaded, when
    /// the page before it ends with the `failure` it repeats.
    fn drop_repeated_failure(&mut self, failure: Option<&str>) {
        let blocks = self.blocks.all();
        let repeated = blocks
            .numbers(blocks.start()..blocks.end())
            .take_while(|&at| !matches!(blocks[at], Block::Turn(_)))
            .find(|&at| {
                matches!(&blocks[at], Block::Warning { message, .. } if Some(message.as_str()) == failure)
            });
        if let Some(at) = repeated {
            self.remove_block(at);
        }
    }

    /// Say of each agent what the page has in it too. `start` is the number of the page's
    /// first block.
    fn join_agents(&mut self, before: HashMap<String, SeenAgent>, start: usize) {
        let after = std::mem::replace(&mut self.agents, before);
        for agent in self.agents.values_mut() {
            for step in &mut agent.steps {
                if let Step::Reported { block } = step {
                    *block += start;
                }
            }
        }
        for (id, agent) in after {
            for step in agent.steps {
                let answer = match step {
                    Step::Reported { block } => Some(block),
                    _ => None,
                };
                let heading = self.agent(id.clone(), step);
                if let Some((at, heading)) = answer.zip(heading) {
                    self.retitle(at, heading);
                }
            }
        }
    }

    /// Put `heading` above the answer at `at`, when it has another one.
    fn retitle(&mut self, at: usize, heading: Heading) {
        let same = |block: &Block| {
            matches!(block, Block::Report { title, state, took_ms, program, .. }
                if (title, state, took_ms, program)
                    == (&heading.title, &heading.state, &heading.took_ms, &heading.program))
        };
        if self.blocks.get(at).is_none_or(same) {
            return;
        }
        self.preserve(at);
        if let Some(Block::Report {
            title,
            state,
            took_ms,
            program,
            ..
        }) = self.blocks.get_mut(at)
        {
            *title = heading.title;
            *state = heading.state;
            *took_ms = heading.took_ms;
            *program = heading.program;
        }
        // How it ended decides whether it is folded with what is around it.
        self.mark(group_start_at(self.blocks.all(), self.transcript, at));
    }
}

/// How many events a page holds that comes as the person scrolls up.
pub(crate) const PAGE: usize = 400;
/// How many it holds when what is wanted is far back, such as the first message.
pub(crate) const LONG_PAGE: usize = 4_000;

/// About how many rows are loaded before a session is shown: a few screens, and enough for
/// a terminal that is taller than most.
const ROWS: usize = 200;

/// What there is above the first row of what is loaded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Above {
    #[default]
    Nothing,
    /// Older messages, which come as the person scrolls up to them.
    Older,
    /// Older messages, up to one of which the person asked to go.
    ToFirst,
    /// Older messages that could not be loaded when they were asked for.
    Failed,
}

/// How far the person is from what is not loaded yet.
#[derive(Debug, Default)]
pub(crate) struct Reading {
    /// Whether the last draw showed rows close to the first one loaded.
    near: bool,
    /// Whether they asked for the first message.
    to_first: bool,
    /// The event before which a page is on its way.
    asked: Option<u64>,
    /// Whether the last page that was asked for did not come.
    failed: bool,
    /// Whether they closed every block that was open. What they ran themselves opens on
    /// its own, and is closed too in a page that comes after that.
    closed: bool,
}

/// `event`, as a stream gives it that did not keep it waiting.
fn streamed(event: Event) -> StreamItem {
    StreamItem::Event {
        event: Box::new(event),
        queued_at_unix_us: None,
    }
}

/// The number of the first event of `page`.
fn first(page: &HistoryPage) -> Option<u64> {
    let event = page.events.first()?;
    event.stamp.as_ref().map(|stamp| stamp.seq)
}

/// Those of `agents` that the session itself started from a definition and are at work.
fn at_work(agents: &[AgentInfo]) -> BTreeMap<String, String> {
    let own = agents
        .iter()
        .filter(|agent| agent.state.is_live() && !agent.id.contains('.'));
    own.filter_map(|agent| Some((agent.id.clone(), agent.definition.clone()?)))
        .collect()
}

impl App {
    /// Show the session as it was at `moment`, with what it opened with below it. `agents`
    /// are those the session has.
    pub(crate) fn joins(&mut self, moment: Moment, agents: Vec<AgentInfo>, warnings: &[Warning]) {
        let Moment {
            mut page,
            live,
            waiting,
            queue,
            unsent,
            ..
        } = moment;
        self.begin(&page);
        let working = at_work(&agents);
        self.knows(agents);
        // Asked as it is asked now, and not as something the log says was.
        page.events
            .retain(|event| !waiting.iter().any(|waits| waits.stamp == event.stamp));
        let asked = page.events.iter().rev().find_map(|event| {
            let at = &event.stamp.as_ref()?.ts;
            let asks = matches!(event.payload, EventPayload::ModelRequest { .. });
            asks.then(|| crate::commands::millis_of(at)).flatten()
        });
        self.replay(page.events.into_iter().map(streamed), warnings);
        for event in waiting.into_iter().chain(live) {
            self.apply(streamed(event));
        }
        // Last, because the log of a fork has the agents of the session it is a copy of.
        self.working = working;
        self.queue_changed(queue, unsent);
        // The first word of a thought is in no log, and the request for it is close.
        if self.thinking.is_some() {
            let ago = asked.and_then(crate::joining::ago);
            let asked = ago.and_then(|ago| Instant::now().checked_sub(ago));
            self.thinking = asked.or(self.thinking);
        }
    }

    /// The page to load before the session is shown, if any, as [`App::older_wanted`] gives
    /// it. Its start is where the turn began that runs, or anything before it that says what
    /// is shown around the transcript: how the last turn ended, and the tokens of a reply.
    pub(crate) fn older_needed(&self) -> Option<(u64, usize)> {
        let before = self.older.filter(|_| !self.reading.failed)?;
        // Nothing that is loaded says whether it is within a turn.
        let unsure = self.turn.is_none() && self.log_end.is_none();
        if unsure || self.usage.is_none() {
            return Some((before, LONG_PAGE));
        }
        let rows = |unit: &Unit| match unit {
            Unit::Block(at) => match &self.blocks[*at] {
                Block::Reply { text, .. } | Block::User { text, .. } => text.lines().count() + 1,
                _ => 2,
            },
            Unit::Group { .. } => 2,
        };
        let units = units(self.blocks.all(), TranscriptVerbosity::Condensed);
        (units.iter().map(rows).sum::<usize>() < ROWS).then_some((before, PAGE))
    }

    /// Say whether the session is `busy`, once what the log says of its last turn is known.
    /// A log that ends within a turn is that of one that runs, or that was cut off.
    pub(crate) fn is_busy(&mut self, busy: bool) {
        let open = self.turn.is_some() || (self.older.is_some() && self.log_end.is_none());
        if !busy {
            self.turn_since = None;
            self.turn_ms = None;
            // Nor does the last call or word that the log has go on.
            self.reviews.rests();
            self.drop_composing();
            if !self.person_running() && !self.queue.owes() {
                self.status = Status::Idle;
            }
        } else if open && self.status == Status::Idle {
            self.set_status(Status::Working);
        }
    }

    /// What there is above the first row of what is loaded.
    pub(crate) fn above(&self) -> Above {
        match &self.reading {
            _ if self.older.is_none() => Above::Nothing,
            reading if reading.failed => Above::Failed,
            reading if reading.to_first || self.aims_older() => Above::ToFirst,
            _ => Above::Older,
        }
    }

    /// The page to ask for now, if any: the event it ends before, and how many events it
    /// holds. The caller says with [`App::older_asked`] that it asked.
    pub(crate) fn older_wanted(&self) -> Option<(u64, usize)> {
        let before = self.older?;
        let Reading {
            near,
            to_first,
            asked,
            failed,
            ..
        } = self.reading;
        if asked.is_some() || failed {
            return None;
        }
        match (to_first || self.aims_older() || self.finds_older(), near) {
            (true, _) => Some((before, LONG_PAGE)),
            (false, true) => Some((before, PAGE)),
            (false, false) => None,
        }
    }

    /// The page that ends before the event `before` is on its way.
    pub(crate) fn older_asked(&mut self, before: u64) {
        self.reading.asked = Some(before);
    }

    /// The page asked for that ends before `before` is there, or could not be had.
    pub(crate) fn older_came(&mut self, before: u64, page: Option<HistoryPage>) {
        if self.reading.asked != Some(before) {
            return;
        }
        self.reading.asked = None;
        // One with nothing in it, although there is more, would be asked for forever.
        match page.filter(|page| !page.events.is_empty() || !page.more) {
            Some(page) => {
                self.put_in_front(page);
                self.nears_aim();
                self.finds_more();
            }
            None => self.reading.failed = true,
        }
    }

    /// The last draw was close to the first row loaded, or was not.
    pub(super) fn near_first(&mut self, near: bool) {
        self.reading.near = near;
    }

    /// The person moves the view on their own, so it no longer goes to the first message.
    /// Going `up` tries once more to load what did not come. Says whether it does.
    pub(super) fn scrolls(&mut self, up: bool) -> bool {
        self.reading.to_first = false;
        self.gives_up_aim();
        up && std::mem::take(&mut self.reading.failed)
    }

    /// The person closed every block that was open.
    pub(super) fn closes_all(&mut self) {
        self.reading.closed = true;
    }

    /// Show the first message, once it is loaded.
    pub(super) fn go_to_first(&mut self) {
        self.gives_up_aim();
        self.follow = false;
        self.scroll = 0;
        self.reading.failed = false;
        self.reading.to_first = self.older.is_some();
    }

    /// Put `page`, which ends right before what is loaded, in front of it, and leave the
    /// screen as it is.
    pub(super) fn put_in_front(&mut self, page: HistoryPage) {
        let seam = self.blocks.start();
        self.conversation.join(page);
        if self.reading.closed {
            let loaded = self.blocks.numbered_mut().take_while(|&(at, _)| at < seam);
            for (_, block) in loaded {
                if let Block::Tool(tool) = block {
                    tool.expanded = false;
                }
            }
        }
        let Conversation { blocks, frozen, .. } = &mut self.conversation;
        let rendered = self.rendered.get_mut();
        let Moved { live, shown } = rendered.put_in_front(blocks.all(), seam, frozen.as_mut());
        self.bottom = self.bottom.saturating_add_signed(live);
        // A view that has only just begun to follow holds no row.
        if !(self.follow && self.scroll == 0) {
            self.scroll = self.scroll.saturating_add_signed(shown);
        }
        if self.reading.to_first && self.older.is_none() {
            self.reading.to_first = false;
            self.scroll = 0;
        }
    }
}

#[cfg(test)]
pub(crate) mod log;
#[cfg(test)]
mod screen;
#[cfg(test)]
mod tests;
