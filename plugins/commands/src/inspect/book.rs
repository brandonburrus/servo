//! The rows of the page, one for each step of the session and of its agents.

use std::sync::OnceLock;

use servo_agent_plugin_sdk::{
    AgentState, Browser, BrowserCell, BrowserColumn, BrowserRow, BrowserRowKind, BrowserSource,
    BrowserView, CallId, EventPayload, InspectedStep, Inspection, ModelNames, PagePart, PriceTable,
    PromptReport, Role, SentRequests, SessionId, SessionMeta, Sheet, StepKind,
};

use super::beside::{blocked, calls};
use super::compaction::{Came, Unsent};
use super::figures::{self, Figures, Span, count, covered, many, summarizing, time};
use super::message::plus;
use super::permissions::let_run_by;
use super::words::{Outcome, Told, asked_reviewer, ended, first, line, said, told};

/// Whether `step` is the command that the call `id` ran.
pub(super) fn ran(step: &InspectedStep, id: &str) -> bool {
    step.kind == StepKind::Command
        && step.events.iter().any(|event| match &event.payload {
            EventPayload::ToolStarted { call_id, .. }
            | EventPayload::ToolVetoed { call_id, .. } => call_id.as_str() == id,
            _ => false,
        })
}

/// Whether `step` is the message `id`.
fn wrote(step: &InspectedStep, id: &str) -> bool {
    step.events.iter().any(|event| match &event.payload {
        EventPayload::UserMessage { msg_id, .. } | EventPayload::OutsideMessage { msg_id, .. } => {
            msg_id.as_str() == id
        }
        _ => false,
    })
}

/// The views, in the order the page has them.
pub(super) const EVERYTHING: usize = 0;
const COMMANDS: usize = 1;
const PROBLEMS: usize = 2;
const PERMISSIONS: usize = 3;
const COST: usize = 4;

/// The cells of a row.
const NOTE: usize = 0;
const TOOK: usize = 1;
const STATUS: usize = 2;
const ALLOWED: usize = 3;
const INPUT: usize = 4;
const OUTPUT: usize = 5;
const TIME: usize = 6;
const MONEY: usize = 7;
const CELLS: usize = 8;

/// The colour of what an agent did. No other row has it.
pub(super) const AGENT: Role = Role::Agent;

/// The session, or one of its agents.
pub(super) struct Log {
    /// Whether it is that of an agent.
    pub(super) is_agent: bool,
    /// The session of an agent, once it has one.
    pub(super) session: Option<SessionId>,
    /// What the agent was called. The session has no name here.
    pub(super) label: String,
    pub(super) state: Option<AgentState>,
    /// The row of the step that started the agent.
    pub(super) opener: Option<usize>,
    pub(super) steps: Vec<InspectedStep>,
    pub(super) sent: SentRequests,
    /// What is wrong with the log, when something is.
    pub(super) unread: Option<String>,
    /// The row of its first step.
    pub(super) from: usize,
    /// The logs of its agents, and of theirs.
    pub(super) below: Vec<usize>,
    /// What its own steps took and cost.
    pub(super) own: Figures,
    /// When it worked.
    pub(super) spans: Vec<Span>,
}

/// The sessions on either side of a handoff, by title.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Handoffs {
    /// The one that wrote the first message of this one.
    pub(super) from: Option<String>,
    /// Those that began with a message that this one wrote, the first one first.
    pub(super) to: Vec<String>,
}

impl Handoffs {
    /// Those of `id` among `all`.
    pub(super) fn of(id: &SessionId, all: &[SessionMeta]) -> Self {
        let called = |meta: &SessionMeta| {
            let title = meta.title.clone().filter(|title| !title.is_empty());
            title.unwrap_or_else(|| meta.id.to_string())
        };
        let find = |id: &SessionId| all.iter().find(|meta| meta.id == *id);
        let from = find(id).and_then(|meta| meta.handed_off_from.as_ref());
        let went = |meta: &&SessionMeta| meta.handed_off_from.as_ref() == Some(id);
        let mut to: Vec<&SessionMeta> = all.iter().filter(went).collect();
        to.sort_by_key(|meta| &meta.created_at);
        Self {
            from: from.and_then(find).map(called),
            to: to.into_iter().map(called).collect(),
        }
    }
}

/// Everything the page can show.
pub(super) struct Book {
    pub(super) logs: Vec<Log>,
    /// The log and the step of each row.
    pub(super) places: Vec<(usize, usize)>,
    /// What each step took and cost by itself.
    pub(super) figures: Vec<Figures>,
    /// When the message of each row was worked on.
    pub(super) spans: Vec<Option<Span>>,
    /// The command line of each row that is one.
    pub(super) lines: Vec<Option<String>>,
    /// The parts of the prompt, by name.
    pub(super) prompt: Option<PromptReport>,
    /// What each row says, in lower case, for a search.
    said: OnceLock<Vec<String>>,
    /// What people call the models.
    pub(super) names: ModelNames,
    /// Whether an app reads it, which is told more than the terminal shows: who let a command
    /// run, which call it was, and what a step added to the context.
    pub(super) is_for_app: bool,
    /// Whom the session was handed off to and from.
    pub(super) handoffs: Handoffs,
}

impl Book {
    pub(super) fn new(
        inspection: Inspection,
        prices: &PriceTable,
        prompt: Option<PromptReport>,
    ) -> Self {
        let mut logs = vec![Log::new(
            String::new(),
            None,
            inspection.steps,
            inspection.sent,
            inspection.unread,
        )];
        let parents: Vec<Option<usize>> =
            inspection.agents.iter().map(|agent| agent.parent).collect();
        logs.extend(inspection.agents.into_iter().map(|agent| {
            let log = Log::new(
                agent.label,
                agent.state,
                agent.steps,
                agent.sent,
                agent.unread,
            );
            Log {
                session: agent.session,
                ..log
            }
        }));
        let mut from = 0;
        for log in &mut logs {
            log.is_agent = from > 0;
            log.from = from;
            from += log.steps.len();
        }
        for (agent, parent) in parents.iter().enumerate() {
            let mut above = Some(*parent);
            while let Some(parent) = above {
                let log = parent.map_or(0, |parent| parent + 1);
                logs[log].below.push(agent + 1);
                above = parent.map(|parent| parents[parent]);
            }
        }
        for log in 0..logs.len() {
            for step in 0..logs[log].steps.len() {
                let (kind, agent) = (logs[log].steps[step].kind, logs[log].steps[step].agent);
                if let (StepKind::Agent, Some(agent)) = (kind, agent) {
                    logs[agent + 1].opener = Some(logs[log].from + step);
                }
            }
        }
        let mut figures = Vec::with_capacity(from);
        let mut spans = Vec::with_capacity(from);
        for log in &mut logs {
            let own = figures.len();
            for (index, step) in log.steps.iter().enumerate() {
                figures.push(Figures::of(step, leads(&log.steps, index), prices));
            }
            for figure in &figures[own..] {
                log.own.add(figure);
            }
            let worked = figures::spans(&log.steps);
            log.spans = worked.iter().flatten().copied().collect();
            log.spans.extend(log.steps.iter().flat_map(summarizing));
            spans.extend(worked);
        }
        let places = logs
            .iter()
            .enumerate()
            .flat_map(|(log, held)| (0..held.steps.len()).map(move |step| (log, step)))
            .collect();
        let lines = logs
            .iter()
            .flat_map(|log| &log.steps)
            .map(|step| match step.kind {
                StepKind::Command | StepKind::Shell => line(step),
                _ => None,
            })
            .collect();
        Self {
            logs,
            places,
            figures,
            spans,
            lines,
            prompt,
            said: OnceLock::new(),
            names: ModelNames::default(),
            is_for_app: false,
            handoffs: Handoffs::default(),
        }
    }

    /// Say also what only an app shows.
    pub(super) fn for_app(mut self) -> Self {
        self.is_for_app = true;
        self
    }

    /// Name the sessions that the work came from and went on in.
    pub(super) fn with_handoffs(mut self, handoffs: Handoffs) -> Self {
        self.handoffs = handoffs;
        self
    }

    /// Call the models by `names`.
    pub(super) fn with_names(mut self, names: ModelNames) -> Self {
        self.names = names;
        self
    }

    pub(super) fn step(&self, row: usize) -> Option<(&Log, &InspectedStep)> {
        let (log, step) = *self.places.get(row)?;
        let log = &self.logs[log];
        Some((log, &log.steps[step]))
    }

    /// The rows that answer to the message at `row`, which it is one of.
    pub(super) fn turn(&self, row: usize) -> Vec<usize> {
        let Some((log, _)) = self.step(row) else {
            return Vec::new();
        };
        let head = row - log.from;
        std::iter::once(row)
            .chain(
                log.steps
                    .iter()
                    .enumerate()
                    .skip(head)
                    .filter(|(_, step)| step.under == Some(head))
                    .map(|(step, _)| log.from + step),
            )
            .collect()
    }

    /// How long the message at `row` was worked on, a compaction after its turn included.
    pub(super) fn took(&self, row: usize) -> u64 {
        let rows = self.turn(row);
        let steps = rows.iter().filter_map(|row| self.step(*row));
        let compacting = steps.flat_map(|(_, step)| summarizing(step));
        covered(self.spans[row].into_iter().chain(compacting).collect())
    }

    /// What `rows` took and cost together.
    pub(super) fn sum(&self, rows: &[usize]) -> Figures {
        let mut sum = Figures::default();
        for row in rows {
            sum.add(&self.figures[*row]);
        }
        sum
    }

    /// What the log `log` and its agents cost, and how long at least one of them worked.
    pub(super) fn total(&self, log: usize) -> (Figures, u64) {
        let log = &self.logs[log];
        let mut sum = log.own;
        let mut spans = log.spans.clone();
        for below in &log.below {
            sum.add(&self.logs[*below].own);
            spans.extend(&self.logs[*below].spans);
        }
        (sum, covered(spans))
    }

    /// What the agent with the id `id` is called.
    pub(super) fn called(&self, log: &Log, id: &str) -> String {
        self.agent(log, id)
            .map_or_else(|| id.to_owned(), |(label, _)| label.to_owned())
    }

    /// The name of an agent that `log` started, and its row.
    pub(super) fn agent<'a>(&'a self, log: &'a Log, id: &str) -> Option<(&'a str, usize)> {
        let at = log.steps.iter().position(|step| {
            step.kind == StepKind::Agent
                && step.events.iter().any(|event| match &event.payload {
                    EventPayload::AgentQueued { id: queued, .. } => queued == id,
                    EventPayload::ChildSpawned { agent_id, .. } => agent_id.as_deref() == Some(id),
                    _ => false,
                })
        })?;
        let agent = log.steps[at].agent?;
        Some((self.logs[agent + 1].label.as_str(), log.from + at))
    }

    /// How many commands `rows` have, how many were refused, and how many failed.
    pub(super) fn tally(&self, rows: impl IntoIterator<Item = usize>) -> Tally {
        let mut tally = Tally::default();
        for row in rows {
            let Some((_, step)) = self.step(row) else {
                continue;
            };
            match step.kind {
                StepKind::Command | StepKind::Shell => {
                    let outcome = Outcome::of(step);
                    tally.commands += 1;
                    match outcome {
                        Outcome::Failed(_) => tally.failed += 1,
                        Outcome::Refused | Outcome::Hooked => tally.refused += 1,
                        Outcome::Blocked => tally.blocked += 1,
                        Outcome::Held => tally.held += 1,
                        // It went on without what it asked for.
                        _ if blocked(step) > 0 => tally.other += 1,
                        _ => {}
                    }
                }
                StepKind::Compaction if matches!(Came::of(step), Came::Failed(..)) => {
                    tally.compactions += 1;
                }
                StepKind::End => tally.early += 1,
                StepKind::Event if told(step, &self.names).problem => tally.other += 1,
                _ => {}
            }
        }
        tally
    }

    /// The rows of the log `log` and of its agents.
    pub(super) fn inside(&self, log: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::once(&log)
            .chain(&self.logs[log].below)
            .copied()
            .collect::<Vec<_>>()
            .into_iter()
            .flat_map(|log| {
                let log = &self.logs[log];
                log.from..log.from + log.steps.len()
            })
    }

    pub(super) fn browser(&self) -> Browser {
        let views = vec![
            BrowserView::new("Everything", vec![NOTE, TOOK, STATUS]),
            BrowserView::new("Commands", vec![NOTE, TOOK, STATUS]).with_within(true),
            BrowserView::new("Problems", vec![NOTE, TOOK, STATUS]).with_within(true),
            BrowserView::new("Permissions", vec![ALLOWED])
                .with_within(true)
                .with_other(true),
            BrowserView::new("Cost & time", vec![INPUT, OUTPUT, TIME, MONEY]).with_headings(true),
        ];
        let columns = vec![
            BrowserColumn::new("Note"),
            BrowserColumn::new("Took"),
            BrowserColumn::new("Result"),
            BrowserColumn::new("Allowed"),
            BrowserColumn::new("In"),
            BrowserColumn::new("Out"),
            BrowserColumn::new("Time").with_sorted(Some("Slowest first".to_owned())),
            BrowserColumn::new("Cost").with_sorted(Some("Most expensive first".to_owned())),
        ];
        let rows: Vec<BrowserRow> = (0..self.places.len()).map(|row| self.row(row)).collect();
        // Where the session is now is what a person who opens this just saw.
        let session = &self.logs[0];
        let start = session.from + session.steps.len().saturating_sub(1);
        Browser::new(views, columns, rows).with_start(start)
    }

    /// The row of the command that the call `id` ran, in this session or in an agent. The
    /// last one, for a provider that uses its ids again.
    pub(super) fn command_of(&self, id: &str) -> Option<usize> {
        self.places.iter().rposition(|(log, step)| {
            let step = &self.logs[*log].steps[*step];
            ran(step, id)
        })
    }

    /// The page as it opens on what the message or the agent's session `id` cost, or on what
    /// everything did without one. `None` when there is no such thing.
    pub(super) fn opened_on_cost(&self, id: &str) -> Option<Browser> {
        let browser = self.browser().with_view(COST);
        if id.is_empty() {
            return Some(browser);
        }
        let of = |log: &Log| log.session.as_ref().is_some_and(|own| own.as_str() == id);
        let row = match self.logs.iter().find(|log| of(log)) {
            // One that has done nothing has only the row that started it.
            Some(log) if log.steps.is_empty() => log.opener.unwrap_or(browser.start),
            Some(log) => log.from,
            None => {
                let steps = self.logs[0].steps.iter();
                steps.clone().position(|step| wrote(step, id))?
            }
        };
        Some(browser.with_start(row))
    }

    pub(super) fn row(&self, row: usize) -> BrowserRow {
        let (index, at) = self.places[row];
        let (log, step) = (&self.logs[index], &self.logs[index].steps[at]);
        let mut cells = vec![BrowserCell::default(); CELLS];
        let own = &self.figures[row];
        let made = match step.kind {
            StepKind::Session => self.whole(index, &mut cells),
            StepKind::SystemPrompt | StepKind::Tools => {
                let text = match step.kind {
                    StepKind::Tools => "Tool definitions".to_owned(),
                    _ => "System prompt".to_owned(),
                };
                cells[STATUS] = BrowserCell::new(figures::tokens(step.text.len()), Role::Faint);
                BrowserRow::new(text, BrowserCell::new("¶", Role::Steer), vec![EVERYTHING])
            }
            StepKind::Message => {
                let sum = self.sum(&self.turn(row));
                let took = self.took(row);
                figure_cells(&mut cells, &sum, took);
                cells[STATUS] = BrowserCell::new(summary(took, &sum), Role::Faint);
                if let Some(plus) = plus(step) {
                    cells[NOTE] = BrowserCell::new(plus, Role::Faint);
                }
                let said = said(step, self.is_task(index, at), |id| self.called(log, id));
                BrowserRow::new(said.text, said.mark, vec![EVERYTHING, COST])
                    .with_kind(BrowserRowKind::Head)
                    .with_title(Some(said.title))
            }
            StepKind::Thinking => BrowserRow::new(
                first(&step.text),
                BrowserCell::new("◌", Role::Dim),
                vec![EVERYTHING],
            )
            .with_title(Some("The agent thought".to_owned()))
            .with_quiet(true),
            StepKind::Reply => {
                let text = match first(&step.text) {
                    text if text.is_empty() => "The agent said nothing".to_owned(),
                    text => text,
                };
                BrowserRow::new(text, BrowserCell::new("●", Role::Accent), vec![EVERYTHING])
                    .with_title(Some("The agent replied".to_owned()))
            }
            StepKind::Command | StepKind::Shell => self.command(row, step, &mut cells),
            StepKind::Agent => self.agent_row(step, &mut cells),
            StepKind::Compaction => {
                let views = match Came::of(step) {
                    Came::Failed(..) => vec![EVERYTHING, PROBLEMS],
                    _ => vec![EVERYTHING],
                };
                self.compaction_row(row, step, views, &mut cells[STATUS])
            }
            StepKind::End => {
                let (said, mark) = self.ending(row);
                BrowserRow::new(said, mark, vec![EVERYTHING, PROBLEMS])
            }
            _ => match Unsent::of(step) {
                Some(unsent) => {
                    self.unsent_row(row, step, &unsent, vec![EVERYTHING], &mut cells[STATUS])
                }
                None => event(told(step, &self.names)),
            },
        };
        let mut made = made
            .with_at(step.clock.clone())
            .with_under(step.under.map(|under| log.from + under))
            .with_within(log.opener)
            .with_faded(step.replaced_by.is_some());
        if matches!(
            step.kind,
            StepKind::Thinking
                | StepKind::Reply
                | StepKind::Command
                | StepKind::Shell
                | StepKind::Event
                | StepKind::Compaction
        ) && (!own.spent().is_none() || own.ms() > 0)
        {
            figure_cells(&mut cells, own, own.ms());
            made.views.push(COST);
        }
        // Some models begin to number their calls anew, so the call alone is not one row's.
        if let (true, 0, Some((seq, call))) = (self.is_for_app, index, call_of(step)) {
            made = made.with_id(format!("{seq}:{call}"));
        }
        made.sheets = vec![Sheet::Details, Sheet::Records];
        if step.request.is_some() {
            made.sheets.extend([Sheet::Request, Sheet::RequestBody]);
        }
        if asked_reviewer(step).next().is_some() {
            made.sheets.extend([Sheet::Review, Sheet::ReviewBody]);
        }
        made.with_cells(cells)
    }

    /// The row that stands for the whole of a log.
    fn whole(&self, index: usize, cells: &mut [BrowserCell]) -> BrowserRow {
        let log = &self.logs[index];
        let (sum, took) = self.total(index);
        figure_cells(cells, &sum, took);
        cells[STATUS] = BrowserCell::new(summary(took, &sum), Role::Faint);
        let plain = |text: String| BrowserCell::new(text, Role::Dim);
        let mut facts = Vec::new();
        if index == 0 {
            let yours = log
                .steps
                .iter()
                .filter(|step| {
                    step.kind == StepKind::Message && said(step, false, str::to_owned).yours
                })
                .count();
            facts.push(plain(many(yours as u64, "message")));
        }
        if !log.below.is_empty() {
            facts.push(plain(many(log.below.len() as u64, "agent")));
        }
        facts.push(plain(time(took)));
        facts.extend(sum.spent().money().map(plain));
        let tally = self.tally(self.inside(index));
        for (many, what) in [(tally.held, "held back"), (tally.blocked, "blocked")] {
            if many > 0 {
                facts.push(BrowserCell::new(format!("{many} {what}"), Role::Warn));
            }
        }
        for (many, what) in [
            (tally.refused, "refused"),
            (tally.failed + tally.compactions, "failed"),
            (tally.early, "ended early"),
        ] {
            if many > 0 {
                facts.push(BrowserCell::new(format!("{many} {what}"), Role::Alert));
            }
        }
        if log.unread.is_some() {
            facts.push(BrowserCell::new("log problem", Role::Alert));
        }
        let (text, name) = match index {
            0 => ("Whole session", "Session".to_owned()),
            _ => ("Whole run of this agent", format!("Agent {}", log.label)),
        };
        BrowserRow::new(
            text,
            BrowserCell::new("≡", Role::Accent),
            vec![EVERYTHING, COST],
        )
        .with_kind(BrowserRowKind::Whole)
        .with_name(Some(name))
        .with_facts(facts)
    }

    fn command(&self, row: usize, step: &InspectedStep, cells: &mut [BrowserCell]) -> BrowserRow {
        let outcome = Outcome::of(step);
        let own = &self.figures[row];
        if let Outcome::Worked(ran)
        | Outcome::Job(ran, _)
        | Outcome::Failed(ran)
        | Outcome::Interrupted(ran) = &outcome
        {
            cells[TOOK] = BrowserCell::new(time(ran.duration_ms), Role::Faint);
        } else if own.wait_ms > 0 {
            cells[TOOK] = BrowserCell::new(time(own.wait_ms), Role::Faint);
        }
        cells[STATUS] = outcome.cell();
        cells[ALLOWED] = match let_run_by(step) {
            Some(who) if self.is_for_app && outcome.ran() => BrowserCell::new(who, Role::Dim),
            _ => outcome.allowed(),
        };
        let mut views = vec![EVERYTHING, COMMANDS];
        let hosts = blocked(step) as u64;
        let calls = calls(step, self.lines[row].as_deref()).len() as u64;
        if hosts > 0 {
            cells[NOTE] = BrowserCell::new(format!("{} blocked", many(hosts, "host")), Role::Warn);
        } else if calls > 0 {
            cells[NOTE] = BrowserCell::new(many(calls, "call"), Role::Faint);
        }
        if outcome.is_problem() || hosts > 0 {
            views.push(PROBLEMS);
        }
        // Where each command says who let it run, the ones that nobody looked at are listed too.
        if was_judged(step) || (self.is_for_app && let_run_by(step).is_some()) {
            views.push(PERMISSIONS);
        }
        let person = step.kind == StepKind::Shell;
        let title = first(&step.text);
        let line = self.lines[row].as_deref().map(first);
        BrowserRow::new(title, outcome.mark(person), views).with_other(line)
    }

    fn agent_row(&self, step: &InspectedStep, cells: &mut [BrowserCell]) -> BrowserRow {
        let index = step.agent.map_or(0, |agent| agent + 1);
        let log = &self.logs[index];
        let (sum, took) = self.total(index);
        figure_cells(cells, &sum, took);
        cells[STATUS] = BrowserCell::new(summary(took, &sum), Role::Faint);
        let (state, tone, problem) = ended(log.state);
        let inner = self.tally(self.inside(index)).problems();
        cells[NOTE] = if log.unread.is_some() {
            BrowserCell::new("Log problem", Role::Alert)
        } else if log.state != Some(AgentState::Finished) {
            BrowserCell::new(state, tone)
        } else if inner > 0 {
            BrowserCell::new(many(inner, "problem"), Role::Warn)
        } else {
            BrowserCell::default()
        };
        let mut views = vec![EVERYTHING, COST];
        if problem {
            views.push(PROBLEMS);
        }
        BrowserRow::new(
            format!("Agent {}", log.label),
            BrowserCell::new("◇", AGENT),
            views,
        )
    }

    /// Whether the step at `at` is what the agent of the log was asked to do.
    pub(super) fn is_task(&self, log: usize, at: usize) -> bool {
        let steps = &self.logs[log].steps;
        log > 0 && steps.iter().position(|step| step.kind == StepKind::Message) == Some(at)
    }

    /// What every row says, in lower case.
    fn said(&self) -> &[String] {
        self.said.get_or_init(|| {
            (0..self.places.len())
                .map(|row| self.haystack(row))
                .collect()
        })
    }

    fn haystack(&self, row: usize) -> String {
        let mut said = String::new();
        if let Some((_, step)) = self.step(row) {
            said.push_str(&step.text);
        }
        for part in self.details(row) {
            let text = match &part {
                PagePart::Text { text, .. }
                | PagePart::Note { text }
                | PagePart::Command { text }
                | PagePart::Output { text } => text,
                PagePart::Field { value, .. } => value,
                PagePart::Record { json, .. } => json.as_deref().unwrap_or_default(),
                _ => continue,
            };
            said.push('\n');
            said.push_str(text);
        }
        said.to_lowercase()
    }
}

impl Log {
    fn new(
        label: String,
        state: Option<AgentState>,
        steps: Vec<InspectedStep>,
        sent: SentRequests,
        unread: Option<String>,
    ) -> Self {
        Self {
            is_agent: false,
            session: None,
            label,
            state,
            opener: None,
            steps,
            sent,
            unread,
            from: 0,
            below: Vec::new(),
            own: Figures::default(),
            spans: Vec::new(),
        }
    }
}

/// How many commands there are, and what became of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Tally {
    pub(super) commands: u64,
    pub(super) failed: u64,
    pub(super) refused: u64,
    pub(super) blocked: u64,
    /// Those that the reviewer flagged.
    pub(super) held: u64,
    /// Compactions that changed nothing.
    pub(super) compactions: u64,
    /// Turns that ended early.
    pub(super) early: u64,
    /// Problems of something else.
    pub(super) other: u64,
}

impl Tally {
    pub(super) fn problems(&self) -> u64 {
        self.failed
            + self.refused
            + self.blocked
            + self.held
            + self.compactions
            + self.early
            + self.other
    }
}

/// Whether the step at `at` is the first that its reply made.
pub(super) fn leads(steps: &[InspectedStep], at: usize) -> bool {
    let before = at.checked_sub(1).map(|before| &steps[before]);
    let same = before.is_some_and(|before| {
        before.request == steps[at].request && before.kind != StepKind::Event
    });
    steps[at].request.is_none() || !same
}

/// The call that a command of the agent ran as, and the event it started with.
fn call_of(step: &InspectedStep) -> Option<(u64, &CallId)> {
    step.events.iter().find_map(|event| match &event.payload {
        EventPayload::ToolStarted { call_id, .. } => event.seq().map(|seq| (seq, call_id)),
        _ => None,
    })
}

/// Whether anybody or anything was asked if the command may run.
fn was_judged(step: &InspectedStep) -> bool {
    step.events.iter().any(|event| {
        matches!(
            event.payload,
            EventPayload::PermissionReviewed { .. }
                | EventPayload::PermissionRequested { .. }
                | EventPayload::PermissionResolved { .. }
                | EventPayload::ApprovalRequested { .. }
                | EventPayload::ApprovalResolved { .. }
                | EventPayload::ToolVetoed { .. }
        )
    })
}

fn event(told: Told) -> BrowserRow {
    let mut views = vec![EVERYTHING];
    if told.problem {
        views.push(PROBLEMS);
    }
    if told.permission {
        views.push(PERMISSIONS);
    }
    BrowserRow::new(told.text, told.mark, views).with_quiet(!told.problem)
}

/// `57.7s  $0.0926`, without the money when no price is known.
fn summary(took: u64, sum: &Figures) -> String {
    match sum.spent().money() {
        Some(money) => format!("{}  {money}", time(took)),
        None => time(took),
    }
}

/// The cells of the view of cost and time.
fn figure_cells(cells: &mut [BrowserCell], sum: &Figures, took: u64) {
    let spent = sum.spent();
    if !spent.is_none() {
        cells[INPUT] = BrowserCell::new(count(spent.input), Role::Dim);
        cells[OUTPUT] = BrowserCell::new(count(spent.output), Role::Dim);
        cells[MONEY] = match spent.money() {
            Some(money) => BrowserCell::new(money, Role::Dim)
                .with_value(Some(u64::try_from(spent.cost).unwrap_or(u64::MAX))),
            None => BrowserCell::new("Unknown", Role::Faint),
        };
    }
    cells[TIME] = BrowserCell::new(time(took), Role::Dim).with_value(Some(took));
}

impl BrowserSource for Book {
    fn read(&self, row: usize, sheet: Sheet) -> Vec<PagePart> {
        match sheet {
            Sheet::Details => self.details(row),
            Sheet::Records => self.records(row),
            Sheet::Request => self.request(row),
            Sheet::RequestBody => self.body(row),
            Sheet::Review => self.review(row),
            Sheet::ReviewBody => self.review_body(row),
            _ => Vec::new(),
        }
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let said = self.said().iter().enumerate();
        said.filter(|(_, said)| said.contains(&text))
            .map(|(row, _)| row)
            .collect()
    }
}
