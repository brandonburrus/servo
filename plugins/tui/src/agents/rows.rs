//! What the `/agents` screen says of each agent: its row, and the details beside it.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

use servo_agent_plugin_sdk::palette::Role;
use servo_agent_plugin_sdk::protocol::{RunOfWorkflow, WorkflowState, workflow_title};
use servo_agent_plugin_sdk::{
    AgentInfo, AgentState, AssistantBlock, Browser, BrowserCell, BrowserColumn, BrowserRow,
    BrowserRowKind, BrowserSource, BrowserView, Event, EventPayload, HelpEntry, Page, PageAction,
    PageKey, PagePart, ProgramVersion, PromptAdornmentSpan, RunStep, Sheet, WorkflowRun,
    WorkflowStepKind, WorkflowStepState, read_only_mark,
};

/// What can be done to a row: open the conversation of an agent, stop it, or start one that
/// a person set up.
pub(super) const OPEN: &str = "open";
pub(super) const STOP: &str = "stop";
pub(super) const START: &str = "start";

/// The tone of what an agent is doing, which no other work has.
const AT_WORK: Role = Role::Agent;

/// The list as it is shown: each row with what stands beside it.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Listed {
    rows: Vec<BrowserRow>,
    details: Vec<Vec<PagePart>>,
    /// What each row can be found by, in lower case.
    words: Vec<String>,
    empty: Vec<PagePart>,
}

impl Listed {
    /// The list of `agents`, which are not known yet when there are none, and of the ones a
    /// person can start. Those of a workflow stand under it, and `run` is the newest run.
    /// `answers` are what those that have ended said last.
    pub(super) fn of(
        agents: Option<&[AgentInfo]>,
        run: Option<&WorkflowRun>,
        starts: &[HelpEntry],
        answers: &HashMap<String, Option<String>>,
        now_ms: u64,
        stop: Option<PageKey>,
    ) -> Self {
        let mut list = Self::default();
        let Some(agents) = agents else {
            return list;
        };
        list.empty = vec![
            PagePart::text(super::NONE),
            PagePart::text(""),
            PagePart::note(super::NONE_HOW),
        ];
        let ordered = in_order(agents);
        let flows = Flow::all(&ordered, agents, run);
        let (apart, alone): (Vec<_>, Vec<_>) = ordered
            .into_iter()
            .partition(|agent| workflow_of(agent, agents).is_some());
        for (live, title) in [(true, "Running"), (false, "Ended")] {
            let flows = flows.iter().filter(|flow| flow.is_live() == live);
            let mut group = Vec::new();
            for flow in flows {
                group.push(flow.listed(now_ms, stop));
                let own = apart
                    .iter()
                    .filter(|agent| workflow_of(agent, agents).as_ref() == Some(&flow.of));
                group.extend(own.map(|agent| listed(agent, agents, answers, now_ms, stop)));
            }
            let alone = alone.iter().filter(|agent| agent.state.is_live() == live);
            group.extend(alone.map(|agent| listed(agent, agents, answers, now_ms, stop)));
            list.group(title, group.into_iter(), |item| item);
        }
        let own = starts.iter().filter(|entry| entry.group.is_empty());
        list.group("You can start", own, startable);
        let mut apart: Vec<&str> = starts.iter().map(|entry| entry.group.as_str()).collect();
        apart.dedup();
        for title in apart.into_iter().filter(|title| !title.is_empty()) {
            let group = starts.iter().filter(|entry| entry.group == title);
            list.group(title, group, startable);
        }
        list
    }

    /// Add the rows of `items` under the heading `title`.
    fn group<T>(
        &mut self,
        title: &str,
        items: impl Iterator<Item = T>,
        says: impl Fn(T) -> (BrowserRow, Vec<PagePart>, String),
    ) {
        let label = self.rows.len();
        let heading = BrowserRow::new(title, BrowserCell::default(), vec![0])
            .with_kind(BrowserRowKind::Label);
        self.push(heading, Vec::new(), String::new());
        for item in items {
            let (row, details, words) = says(item);
            self.push(row.with_under(Some(label)), details, words.to_lowercase());
        }
        if self.rows.len() == label + 1 {
            self.rows.pop();
            self.details.pop();
            self.words.pop();
        }
    }

    fn push(&mut self, row: BrowserRow, details: Vec<PagePart>, words: String) {
        self.rows.push(row);
        self.details.push(details);
        self.words.push(words);
    }

    /// The page of the list, which opens on the row `start`.
    pub(super) fn page(&self, start: usize) -> Page {
        let view = BrowserView::new("", vec![0]);
        let browser = Browser::new(
            vec![view],
            vec![BrowserColumn::new("Age")],
            self.rows.clone(),
        );
        let browser = browser.with_start(start).with_empty(self.empty.clone());
        Page::browser("Agents", browser, self.clone())
    }

    /// The first row there is something to do on, or the top of an empty list.
    pub(super) fn first(&self) -> usize {
        usize::from(!self.rows.is_empty())
    }

    /// The row of agent `id`.
    pub(super) fn row_of(&self, id: &str) -> Option<usize> {
        let id = agent_id(id);
        self.rows.iter().position(|row| row.id == id)
    }
}

impl BrowserSource for Listed {
    fn read(&self, row: usize, _sheet: Sheet) -> Vec<PagePart> {
        self.details.get(row).cloned().unwrap_or_default()
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let rows = self.words.iter().enumerate();
        rows.filter(|(_, words)| words.contains(&text))
            .map(|(row, _)| row)
            .collect()
    }
}

/// The row of `agent`, what stands beside it, and what finds it.
fn listed(
    agent: &AgentInfo,
    agents: &[AgentInfo],
    answers: &HashMap<String, Option<String>>,
    now_ms: u64,
    stop: Option<PageKey>,
) -> (BrowserRow, Vec<PagePart>, String) {
    let answer = answers.get(&agent.id).and_then(Option::as_deref);
    let mut actions = vec![PageAction::new(OPEN, Some(PageKey::Enter), "Conversation")];
    if agent.state.is_live() {
        actions.push(PageAction::new(STOP, stop, "Stop"));
    }
    let flow = workflow_of(agent, agents).map(|flow| workflow_title(&flow.name));
    let words = [
        Some(agent.label.as_str()),
        Some(agent.task.as_str()),
        agent.activity.as_deref(),
        agent.reason.as_deref(),
        agent.branch.as_deref(),
        agent.model.as_deref(),
        flow.as_deref(),
        answer,
    ];
    (
        row(agent, agents, now_ms)
            .with_id(agent_id(&agent.id))
            .with_actions(actions),
        details(agent, agents, answer, now_ms),
        words.into_iter().flatten().collect::<Vec<_>>().join("\n"),
    )
}

/// The run of a workflow that `agent` works for, itself or through the agent above it.
fn workflow_of(agent: &AgentInfo, agents: &[AgentInfo]) -> Option<RunOfWorkflow> {
    if agent.workflow.is_some() {
        return agent.workflow.clone();
    }
    let (above, _) = agent.id.rsplit_once('.')?;
    workflow_of(agents.iter().find(|agent| agent.id == above)?, agents)
}

/// A run of a workflow that has agents on the list.
struct Flow<'a> {
    of: RunOfWorkflow,
    /// The run itself, when it is the newest one.
    run: Option<&'a WorkflowRun>,
    /// Whether an agent of it is at work.
    works: bool,
    /// When its first agent started.
    started_at_ms: u64,
}

impl<'a> Flow<'a> {
    /// The runs that `ordered` work for, the newest first.
    fn all(
        ordered: &[&AgentInfo],
        agents: &[AgentInfo],
        run: Option<&'a WorkflowRun>,
    ) -> Vec<Self> {
        let mut flows: BTreeMap<u32, Self> = BTreeMap::new();
        for agent in ordered {
            let Some(of) = workflow_of(agent, agents) else {
                continue;
            };
            let flow = flows.entry(of.number).or_insert_with(|| Self {
                run: run.filter(|run| run.number == of.number),
                of,
                works: false,
                started_at_ms: agent.started_at_ms,
            });
            flow.works |= agent.state.is_live();
            flow.started_at_ms = flow.started_at_ms.min(agent.started_at_ms);
        }
        flows.into_values().rev().collect()
    }

    /// Whether it is at work, or waits for the owner.
    fn is_live(&self) -> bool {
        let goes_on =
            |run: &WorkflowRun| run.state.is_live() || run.state == WorkflowState::Blocked;
        self.works || self.run.is_some_and(goes_on)
    }

    /// How far it is, in few words: the entries of the step that is at work, when it has some.
    fn so_far(&self, now_ms: u64) -> String {
        let steps = self.run.map_or(&[][..], |run| &run.steps);
        let now = steps
            .iter()
            .filter(|step| step.state == WorkflowStepState::Running);
        match now.clone().find_map(|step| step.entries) {
            Some(entries) => format!("{} of {}", entries.ended, entries.all),
            None => ago(self.started_at_ms, now_ms),
        }
    }

    fn listed(&self, now_ms: u64, stop: Option<PageKey>) -> (BrowserRow, Vec<PagePart>, String) {
        let title = workflow_title(&self.of.name);
        let mut actions = Vec::new();
        // The page of the workflows opens on the newest run.
        if self.run.is_some() {
            actions.push(PageAction::new(OPEN, Some(PageKey::Enter), "Workflow"));
            if self.is_live() {
                actions.push(PageAction::new(STOP, stop, "Stop"));
            }
        }
        let row = BrowserRow::new(&title, BrowserCell::new("❯", Role::Workflow), vec![0])
            .with_id(run_id(self.of.number))
            .with_cells(vec![BrowserCell::new(self.so_far(now_ms), Role::Dim)])
            .with_actions(actions);
        (row, self.details(now_ms), title)
    }

    fn details(&self, now_ms: u64) -> Vec<PagePart> {
        let started = format!("{} ago", ago(self.started_at_ms, now_ms));
        let Some(run) = self.run else {
            return vec![
                PagePart::text("An earlier run of this session."),
                PagePart::text(""),
                PagePart::field("Started", started),
            ];
        };
        let mut parts = Vec::new();
        if !run.about.is_empty() {
            parts.extend([PagePart::text(&run.about), PagePart::text("")]);
        }
        let (says, tone) = run_says(run.state);
        parts.push(PagePart::Field {
            name: "State".to_owned(),
            value: says.to_owned(),
            tone,
        });
        if let Some(why) = &run.reason {
            parts.push(PagePart::field("Why", why));
        }
        parts.push(PagePart::field(
            "Started",
            format!("{} ago", ago(run.started_at_ms, now_ms)),
        ));
        if let Some(cost) = run.cost_micros {
            let cost = super::cost(cost);
            let most = run.limits.cost_micros.map(super::cost);
            parts.push(PagePart::field(
                "Cost",
                most.map_or(cost.clone(), |most| format!("{cost} of {most}")),
            ));
        }
        parts.push(PagePart::text(""));
        parts.extend(
            run.steps
                .iter()
                .filter(|step| step.depth == 0)
                .map(step_line),
        );
        parts
    }
}

/// How a run stands, in words.
fn run_says(state: WorkflowState) -> (&'static str, Role) {
    match state {
        WorkflowState::Preparing => ("Getting ready", Role::Workflow),
        WorkflowState::Running => ("Running", Role::Workflow),
        WorkflowState::Blocked => ("Needs you", Role::Warn),
        WorkflowState::Interrupted => ("Cut off", Role::Warn),
        WorkflowState::Limited => ("Stopped by a limit", Role::Warn),
        WorkflowState::Finished => ("Finished", Role::User),
        WorkflowState::Failed => ("Failed", Role::Alert),
        WorkflowState::Stopped => ("Stopped", Role::Faint),
        // A state a later SDK adds.
        _ => ("Unknown", Role::Dim),
    }
}

/// One step of a run, with how it stands.
fn step_line(step: &RunStep) -> PagePart {
    let (mark, tone) = match step.state {
        WorkflowStepState::Running if step.kind == WorkflowStepKind::Ask => ("?", Role::Warn),
        WorkflowStepState::Running => ("◆", Role::Workflow),
        WorkflowStepState::Finished => ("✓", Role::User),
        WorkflowStepState::Failed => ("✗", Role::Alert),
        WorkflowStepState::Interrupted => ("▲", Role::Warn),
        WorkflowStepState::Skipped | WorkflowStepState::LeftOut => ("–", Role::Faint),
        _ => ("◇", Role::Faint),
    };
    let waits = step.state == WorkflowStepState::Waiting;
    let more = match step.entries {
        Some(entries) => format!("  {} of {}", entries.ended, entries.all),
        None if waits && step.kind == WorkflowStepKind::Ask => "  asks you".to_owned(),
        None => String::new(),
    };
    PagePart::Spans {
        spans: vec![
            PromptAdornmentSpan::new(format!("{mark} "), tone),
            PromptAdornmentSpan::new(&step.name, if waits { Role::Dim } else { Role::Prose }),
            PromptAdornmentSpan::new(more, Role::Dim),
        ],
    }
}

/// The row of an agent, which can be called what one that can be started is.
fn agent_id(id: &str) -> String {
    format!("agent:{id}")
}

pub(super) fn agent_of(row: &str) -> Option<&str> {
    row.strip_prefix("agent:")
}

/// The row of the run `number` of a workflow.
pub(super) fn run_id(number: u32) -> String {
    format!("run:{number}")
}

pub(super) fn start_id(entry: &HelpEntry) -> String {
    format!("start:{}", entry.name)
}

/// The row of one that can be started, what stands beside it, and what finds it.
fn startable(entry: &HelpEntry) -> (BrowserRow, Vec<PagePart>, String) {
    let start = PageAction::new(START, Some(PageKey::Enter), "Start one");
    let tone = (!entry.group.is_empty()).then(|| Role::of_agent(&entry.name));
    let row = BrowserRow::new(&entry.name, BrowserCell::new("+", Role::Faint), vec![0])
        .with_id(start_id(entry))
        .with_tone(tone)
        .with_actions(vec![start]);
    let words = format!("{}\n{}", entry.name, entry.summary);
    (row, about(entry), words)
}

/// What stands beside an agent that a person set up.
fn about(entry: &HelpEntry) -> Vec<PagePart> {
    let mut parts = vec![PagePart::text(&entry.summary), PagePart::text("")];
    let facts = entry.facts.iter();
    parts.extend(facts.map(|(name, says)| PagePart::field(name, says)));
    parts
}

/// How an agent stands: the sign in front of it, and the words.
fn standing(state: AgentState) -> (&'static str, &'static str, Role) {
    match state {
        AgentState::Queued => ("◇", "Waiting to start", AT_WORK),
        AgentState::Running => ("◆", "Running", AT_WORK),
        AgentState::Finished => ("✓", "Finished", Role::User),
        AgentState::Failed => ("✗", "Failed", Role::Alert),
        AgentState::Limited => ("▲", "Stopped by a limit", Role::Warn),
        AgentState::Stopped => ("–", "Stopped", Role::Faint),
        AgentState::Interrupted => ("▲", "Cut off", Role::Warn),
        // A state a later SDK adds.
        _ => ("·", "Unknown", Role::Dim),
    }
}

/// The agents in the order they are listed: the ones at work first, the newest first among
/// each, and those an agent started right under it.
pub(super) fn in_order(agents: &[AgentInfo]) -> Vec<&AgentInfo> {
    let mut agents: Vec<&AgentInfo> = agents.iter().collect();
    agents.sort_by(|left, right| {
        let live = right.state.is_live().cmp(&left.state.is_live());
        live.then_with(|| newest(&left.id, &right.id))
    });
    agents
}

fn newest(left: &str, right: &str) -> Ordering {
    let mut left = left.split('.');
    let mut right = right.split('.');
    loop {
        return match (left.next(), right.next()) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Less,
            (Some(_), None) => Ordering::Greater,
            (Some(left), Some(right)) if left == right => continue,
            (Some(left), Some(right)) => {
                let number = |id: &str| id.parse::<u64>().unwrap_or(0);
                number(right).cmp(&number(left))
            }
        };
    }
}

/// How many of the agents above `agent` stand in the same group as it, with the workflow that
/// it works for, which is how far in its row is.
fn depth(agent: &AgentInfo, agents: &[AgentInfo]) -> usize {
    agents
        .iter()
        .filter(|above| above.state.is_live() == agent.state.is_live())
        .filter(|above| {
            let rest = agent.id.strip_prefix(&above.id);
            rest.is_some_and(|rest| rest.starts_with('.'))
        })
        .count()
        + usize::from(workflow_of(agent, agents).is_some())
}

/// How long ago `at_ms` was, in its largest whole unit.
fn ago(at_ms: u64, now_ms: u64) -> String {
    let seconds = now_ms.saturating_sub(at_ms) / 1_000;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3_600 => format!("{}m", seconds / 60),
        3_600..86_400 => format!("{}h", seconds / 3_600),
        _ => format!("{}d", seconds / 86_400),
    }
}

pub(super) fn row(agent: &AgentInfo, agents: &[AgentInfo], now_ms: u64) -> BrowserRow {
    let (mark, _, mut tone) = standing(agent.state);
    if let Some(program) = agent.program.as_ref().filter(|_| tone == AT_WORK) {
        tone = Role::of_agent(program.program.name.as_str());
    }
    let indent = "  ".repeat(depth(agent, agents));
    BrowserRow::new(
        format!("{indent}{}", agent.label),
        BrowserCell::new(mark, tone),
        vec![0],
    )
    .with_name(Some(match workflow_of(agent, agents) {
        Some(flow) => format!("{} › {}", workflow_title(&flow.name), agent.label),
        None => agent.label.clone(),
    }))
    .with_title(Some(agent.label.clone()))
    .with_cells(vec![BrowserCell::new(
        ago(agent.started_at_ms, now_ms),
        Role::Dim,
    )])
}

/// What stands beside the list for one agent. `answer` is what it said last, once it has
/// ended and its log was read.
pub(super) fn details(
    agent: &AgentInfo,
    agents: &[AgentInfo],
    answer: Option<&str>,
    now_ms: u64,
) -> Vec<PagePart> {
    let (_, says, tone) = standing(agent.state);
    let live = agent.state.is_live();
    let mut parts = vec![PagePart::text(&agent.task), PagePart::text("")];
    if let Some(flow) = workflow_of(agent, agents) {
        let title = workflow_title(&flow.name);
        let step = agent.step.as_ref();
        parts.push(PagePart::Field {
            name: "Workflow".to_owned(),
            value: step.map_or(title.clone(), |step| format!("{title}, step {step}")),
            tone: Role::Workflow,
        });
    }
    if let Some(doing) = agent
        .activity
        .as_ref()
        .filter(|doing| live && !doing.is_empty())
    {
        parts.push(PagePart::Field {
            name: "Now".to_owned(),
            value: doing.clone(),
            tone: Role::Steer,
        });
    }
    parts.push(PagePart::Field {
        name: "State".to_owned(),
        value: says.to_owned(),
        tone,
    });
    let mut field = |name: &str, value: Option<String>| {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            parts.push(PagePart::field(name, value));
        }
    };
    field("Why", agent.reason.clone().filter(|_| !live));
    let by = agent
        .id
        .rsplit_once('.')
        .and_then(|(above, _)| agents.iter().find(|agent| agent.id == above))
        .map_or_else(String::new, |above| format!(", by {}", above.label));
    let started = ago(agent.started_at_ms, now_ms);
    field("Started", Some(format!("{started} ago{by}")));
    let ended = agent.ended_at_ms.filter(|_| !live);
    field("Ended", ended.map(|at| format!("{} ago", ago(at, now_ms))));
    let program = agent.program.as_ref();
    if let Some(it) = program {
        let version = &it.program;
        field(
            "Program",
            Some(format!("{} {}", version.name.title(), version.version)),
        );
        let used = it.input_tokens > 0 || it.output_tokens > 0;
        let [input, output] = [it.input_tokens, it.output_tokens].map(crate::cost::tokens);
        let paid = format!("on {}", whose(version));
        field(
            "Tokens",
            Some(match used {
                true => format!("{input} in, {output} out, {paid}"),
                false => paid,
            }),
        );
        field(
            "Limits",
            Some("its own, and Servo's budget counts none of it".to_owned()),
        );
        field("Open it", it.opens_with().filter(|_| !live));
    }
    field("Model", agent.model.clone());
    let requests = match agent.requests {
        1 => "1 request".to_owned(),
        many => format!("{many} requests"),
    };
    let cost = match agent.cost_micros {
        Some(micros) => format!("{}, {requests}", super::cost(micros)),
        None => requests,
    };
    field("Cost", program.is_none().then_some(cost));
    field("Branch", agent.branch.clone());
    // Read as the host marks it, so that no agent is said to be held where nothing holds it.
    let access = match read_only_mark(agent.read_only, agent.enforced) {
        None => None,
        Some(_) if agent.enforced => Some("read only, it changes no files"),
        Some(_) => Some("read only, but nothing here enforces that"),
    };
    field("Can", access.map(str::to_owned));
    field("Number", Some(agent.id.clone()));
    if let Some(answer) = answer.filter(|answer| !live && !answer.trim().is_empty()) {
        parts.push(PagePart::heading("Its answer"));
        parts.push(PagePart::text(answer.trim()));
    }
    parts
}

/// Whose plan or account pays for `program`.
fn whose(program: &ProgramVersion) -> String {
    match program.on_plan {
        true => format!("your {}", program.paid_by()),
        false => program.paid_by().to_owned(),
    }
}

/// What an agent said last, from its log.
pub(super) fn answer(events: &[Event]) -> Option<String> {
    events.iter().rev().find_map(|event| {
        let EventPayload::ModelResponse { blocks, .. } = &event.payload else {
            return None;
        };
        let said: Vec<&str> = blocks
            .iter()
            .filter_map(|block| match block {
                AssistantBlock::Text(block) => Some(block.text.as_str()),
                _ => None,
            })
            .collect();
        let said = said.join("\n\n");
        (!said.trim().is_empty()).then_some(said)
    })
}

/// What stopping an agent does, for the question before it. `below` are the agents under it
/// that are at work.
pub(super) fn stopping(below: usize) -> String {
    match below {
        0 => "What it has done so far is kept.".to_owned(),
        1 => "The agent it started stops too. What they have done so far is kept.".to_owned(),
        many => {
            format!("The {many} agents below it stop too. What they have done so far is kept.")
        }
    }
}

#[cfg(test)]
mod tests;
