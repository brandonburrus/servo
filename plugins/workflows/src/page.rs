//! What `/workflows` shows: the current run with its steps, the workflows that can be
//! started, and past runs. It stays up, and keeps up with the run.

use std::collections::BTreeMap;
use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::{workflow_step, workflow_title};
use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserColumn, BrowserRow, BrowserRowKind, BrowserSource, BrowserView,
    Page, PageAction, PageKey, PagePart, Role, Sheet, WorkflowState,
};

use crate::file::{Kind, Workflow};
use crate::folder::Found;
use crate::live::{Moment, standing};
use crate::run::Progress;
use crate::show::{self, Row};
use crate::start::{limits, outline};
use crate::store::{Told, now_ms};

mod chart;
mod files;
mod up;

pub(crate) use chart::plan;
pub(crate) use up::{attend, last_lines, visualize};

/// The most past runs on the page. `/workflows list` has them all.
const PAST_MAX: usize = 20;

/// The lines of an agent's transcript or a command's output that stand beside the steps.
const PREVIEW_LINES: usize = 5;

/// What the id of a row begins with, before the number of a run or the name of a workflow.
const RUN: &str = "run ";
const WORKFLOW: &str = "workflow ";

const OPEN: &str = "open";
const REDO: &str = "redo";
const SKIP: &str = "skip";
const STOP: &str = "stop";
const RESUME: &str = "resume";
const DIAGRAM: &str = "diagram";
const FOLD: &str = "fold";
const DEFINITION: &str = "definition";

/// What replaces the secrets in a text.
pub(crate) type Redact = dyn Fn(&str) -> String + Send + Sync;

/// What a row of the page is about.
#[derive(Clone, Debug, PartialEq, Eq)]
enum About {
    /// A name over other rows, or entries that are folded into one row.
    Nothing,
    Run(usize),
    /// A step that has started, by its run and its work.
    Work(usize, usize),
    /// A step that has not.
    Step(usize, Row),
    Workflow(usize),
}

/// The workflows and the runs as the page has them.
#[derive(Clone)]
pub(crate) struct Screen {
    /// The newest one first. Only that one can be going.
    runs: Arc<Vec<Arc<Moment>>>,
    found: Arc<Vec<Found>>,
    /// The end of what each agent that works has done, by its work in the current run.
    heard: Arc<BTreeMap<usize, String>>,
    now: u64,
    redact: Arc<Redact>,
    rows: Vec<BrowserRow>,
    about: Vec<About>,
}

/// Who does a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Does {
    Agent,
    Command,
    /// The owner, by an answer.
    Owner,
}

impl Does {
    fn of(kind: &Kind) -> Self {
        match kind {
            Kind::Command { .. } => Self::Command,
            Kind::Ask { .. } => Self::Owner,
            Kind::Agent { .. } | Kind::Group { .. } | Kind::Uses { .. } => Self::Agent,
        }
    }

    /// What a second try is called.
    fn redo(self) -> &'static str {
        match self {
            Self::Owner => "Ask again",
            Self::Agent | Self::Command => "Run again",
        }
    }
}

/// How a step or a run stands: the sign in front of it, and the word.
fn mark(state: Progress, does: Does) -> (BrowserCell, &'static str) {
    let (sign, tone, word) = match state {
        Progress::Waiting => ("○", Role::Faint, "Waiting for its turn"),
        Progress::Running if does == Does::Command => ("●", Role::User, "Running"),
        Progress::Running if does == Does::Owner => ("?", Role::Warn, "Waits for your answer"),
        Progress::Running => ("◆", Role::Agent, "Running"),
        Progress::Interrupted => ("○", Role::Warn, "Interrupted"),
        Progress::Finished => ("✓", Role::User, "Finished"),
        Progress::Failed => ("✕", Role::Alert, "Failed"),
        Progress::Skipped => ("–", Role::Faint, "Skipped"),
        Progress::LeftOut => ("–", Role::Faint, "Left out"),
    };
    (BrowserCell::new(sign, tone), word)
}

fn run_mark(state: WorkflowState) -> BrowserCell {
    let (sign, tone) = match state {
        WorkflowState::Finished => ("✓", Role::User),
        WorkflowState::Blocked | WorkflowState::Interrupted | WorkflowState::Limited => {
            ("▲", Role::Warn)
        }
        WorkflowState::Failed => ("✕", Role::Alert),
        WorkflowState::Stopped => ("–", Role::Faint),
        _ => ("◆", Role::Workflow),
    };
    BrowserCell::new(sign, tone)
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(|first| first.to_uppercase().to_string());
    first.unwrap_or_default() + letters.as_str()
}

/// The last lines of `text` that say something.
pub(crate) fn end_of(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    lines[lines.len().saturating_sub(PREVIEW_LINES)..].join("\n")
}

fn definition() -> PageAction {
    PageAction::new(DEFINITION, Some(PageKey::Letter('d')), "Definition")
}

/// The id of a run's row, and with `work` that of a step's.
fn id(moment: &Moment, work: Option<usize>) -> String {
    let number = moment.stored.number;
    match work {
        Some(work) => format!("{RUN}{number} {work}"),
        None => format!("{RUN}{number}"),
    }
}

impl Screen {
    pub(crate) fn new(
        runs: Vec<Arc<Moment>>,
        found: Arc<Vec<Found>>,
        heard: BTreeMap<usize, String>,
        redact: Arc<Redact>,
    ) -> Self {
        let mut screen = Self {
            runs: Arc::new(runs),
            found,
            heard: Arc::new(heard),
            now: now_ms(),
            redact,
            rows: Vec::new(),
            about: Vec::new(),
        };
        let runs = Arc::clone(&screen.runs);
        let is_live = |at: &usize| runs[*at].goes_on();
        let (current, past): (Vec<usize>, Vec<usize>) = (0..runs.len()).partition(is_live);
        screen.group("Running", current, Self::add_run);
        let found = (0..screen.found.len()).collect();
        screen.group("You can start", found, Self::add_workflow);
        screen.group("Past runs", past, Self::add_run);
        screen
    }

    fn add(&mut self, row: BrowserRow, about: About) -> usize {
        self.rows.push(row);
        self.about.push(about);
        self.rows.len() - 1
    }

    fn group(&mut self, title: &str, all: Vec<usize>, add: fn(&mut Self, usize, usize)) {
        if all.is_empty() {
            return;
        }
        let label = BrowserRow::new(title, BrowserCell::default(), vec![0])
            .with_kind(BrowserRowKind::Label);
        let label = self.add(label, About::Nothing);
        for at in all {
            add(self, at, label);
        }
    }

    fn clean(&self, text: &str) -> String {
        (self.redact)(text)
    }

    fn add_workflow(&mut self, at: usize, label: usize) {
        let found = &self.found[at];
        let sign = match found.read {
            Ok(_) => BrowserCell::new("❯", Role::Workflow),
            Err(_) => BrowserCell::new("▲", Role::Warn),
        };
        let row = BrowserRow::new(workflow_title(&found.name), sign, vec![0])
            .with_tone(Some(Role::Workflow))
            .with_id(format!("{WORKFLOW}{}", found.name))
            .with_under(Some(label));
        self.add(row, About::Workflow(at));
    }

    fn add_run(&mut self, at: usize, label: usize) {
        let runs = Arc::clone(&self.runs);
        let moment = &runs[at];
        let state = standing(moment.run.state());
        let title = workflow_title(&moment.run.workflow().name);
        let says = match moment.goes_on() {
            true if state == WorkflowState::Blocked => {
                format!("needs your input, {}", show::progress(&moment.run))
            }
            true if moment.run.state().is_paused() => {
                format!("{state}, {}", show::progress(&moment.run))
            }
            true => show::progress(&moment.run),
            false => format!("{state}, {}", self.lasted(moment)),
        };
        let row = BrowserRow::new(title, run_mark(state), vec![0])
            .with_tone(Some(Role::Workflow))
            .with_id(id(moment, None))
            .with_under(Some(label))
            .with_cells(vec![BrowserCell::new(says, Role::Dim)]);
        let within = self.add(row, About::Run(at));
        let failed = moment.repairs();
        for step in show::rows(&moment.run) {
            self.add_step(at, step, within, &failed);
        }
    }

    fn add_step(&mut self, at: usize, step: Row, within: usize, failed: &[usize]) {
        let runs = Arc::clone(&self.runs);
        let moment = &runs[at];
        let run = &moment.run;
        let kind = step.work.map(|work| &run.step(work).kind);
        let does = kind.map_or(Does::Agent, Does::of);
        let is_command = does == Does::Command;
        let asks = does == Does::Owner && step.state == Progress::Running;
        let title = self.clean(&match step.many {
            Some(many) => format!("{many} {}", show::state(step.state)),
            None => step.title(),
        });
        let is_numbered =
            step.many.is_none() && step.input.is_none() && workflow_step(&step.name).1.is_some();
        let waits = step.work.is_some_and(|work| failed.contains(&work));
        let time = step.work.and_then(|work| self.took(moment, work));
        let (says, tone) = match (step.state, time) {
            _ if waits || asks => ("needs your input".to_owned(), Role::Warn),
            (Progress::Failed, _) => ("failed".to_owned(), Role::Alert),
            (Progress::Running | Progress::Finished, Some(time)) => (time, Role::Dim),
            _ => (String::new(), Role::Dim),
        };
        let letter = |id, letter, label| PageAction::new(id, Some(PageKey::Letter(letter)), label);
        let mut actions = Vec::new();
        if waits {
            actions.push(letter(REDO, 'r', does.redo()));
            actions.push(letter(SKIP, 's', "Skip"));
        }
        let mut sheets = vec![Sheet::Details];
        let told = step.work.and_then(|work| moment.stored.steps.get(&work));
        if told.is_some_and(|told| told.agent.is_some()) {
            actions.push(PageAction::new(OPEN, Some(PageKey::Enter), "Open"));
        } else if is_command {
            sheets.push(Sheet::Whole);
        }
        let text = format!("{}{title}", "  ".repeat(step.depth));
        let row = BrowserRow::new(text, mark(step.state, does).0, vec![0])
            .with_id(
                step.work
                    .map(|work| id(moment, Some(work)))
                    .unwrap_or_default(),
            )
            .with_numbered(is_numbered)
            .with_name(Some(title.clone()))
            .with_title(Some(title))
            .with_quiet(matches!(step.state, Progress::Waiting | Progress::LeftOut))
            .with_cells(vec![BrowserCell::new(says, tone)])
            .with_within(Some(within))
            .with_sheets(sheets)
            .with_actions(actions)
            .with_follow(is_command && step.state == Progress::Running);
        let about = match (step.work, step.many) {
            (Some(work), _) => About::Work(at, work),
            (None, None) => About::Step(at, step),
            (None, Some(_)) => About::Nothing,
        };
        self.add(row, about);
    }

    /// How long a step has taken so far.
    fn took(&self, moment: &Moment, work: usize) -> Option<String> {
        let told = moment.stored.steps.get(&work)?;
        let end = told.ended_ms.unwrap_or(self.now);
        Some(show::lasted_ms(end.saturating_sub(told.started_ms)))
    }

    fn lasted(&self, moment: &Moment) -> String {
        show::lasted_ms(moment.stored.lasted_ms(self.now))
    }

    /// The row to begin with: the step of the current run that most likely brought the
    /// person here, and the first row when nothing runs.
    fn start(&self) -> usize {
        let Some(at) = self.runs.iter().position(|run| run.goes_on()) else {
            return 0;
        };
        let moment = &self.runs[at];
        let mut waiting = moment.repairs();
        waiting.extend(moment.run.questions());
        let steps = || {
            self.about
                .iter()
                .enumerate()
                .filter_map(move |(row, about)| match about {
                    About::Work(run, work) if *run == at => Some((row, *work)),
                    _ => None,
                })
        };
        // A group runs because of what is in it, so that is where to look.
        let works = |work: usize| {
            let work = &moment.run.record.works[work];
            work.state == Progress::Running && work.is_leaf()
        };
        let mut waits = steps().filter(|(_, work)| waiting.contains(work));
        let mut going = steps().filter(|(_, work)| works(*work));
        let first = waits
            .next()
            .or_else(|| going.next())
            .or_else(|| steps().next_back());
        first.map_or(0, |(row, _)| row)
    }

    /// The page as it opens.
    pub(crate) fn opening(&self) -> Page {
        self.page_at(self.start())
    }

    /// The page anew, with the person where they were.
    fn page(&self) -> Page {
        self.page_at(0)
    }

    fn page_at(&self, start: usize) -> Page {
        let mut actions = Vec::new();
        let mut going = self.runs.iter().filter(|run| run.goes_on());
        if going.next().is_some_and(|it| it.run.state().is_paused()) {
            let key = Some(PageKey::Letter('r'));
            actions.push(PageAction::new(RESUME, key, "Resume the run"));
        }
        if self.runs.iter().any(|run| run.goes_on()) {
            let key = Some(PageKey::Letter('x'));
            actions.push(PageAction::new(STOP, key, "Stop the run"));
        }
        if !self.rows.is_empty() {
            let key = Some(PageKey::Letter('v'));
            actions.push(PageAction::new(DIAGRAM, key, "Diagram"));
            actions.push(definition());
        }
        let empty = vec![
            PagePart::text("No workflows yet."),
            PagePart::text(""),
            PagePart::note(
                "A workflow is a plan of agents and commands that Servo runs from start to end. \
                 Ask for one in your own words, and it is written to .servo/workflows/.",
            ),
        ];
        let columns = vec![BrowserColumn::new("State")];
        let browser = Browser::new(
            vec![BrowserView::new("", vec![0])],
            columns,
            self.rows.clone(),
        )
        .with_start(start)
        .with_actions(actions)
        .with_empty(empty);
        Page::browser("Workflows", browser, self.clone())
    }

    /// Whether the page would say something else of `other`.
    fn differs(&self, other: &Self) -> bool {
        // What goes on has clocks.
        self.runs.iter().any(|run| run.goes_on())
            || self.rows != other.rows
            || self.heard != other.heard
    }

    /// The run that a row or a box is of, and its step when it is one that has started.
    fn run_of(&self, row: &str) -> Option<(&Moment, Option<usize>)> {
        let (number, work) = match row.strip_prefix(RUN)?.split_once(' ') {
            Some((number, work)) => (number, Some(work.parse().ok()?)),
            None => (row.strip_prefix(RUN)?, None),
        };
        let number: u32 = number.parse().ok()?;
        let moment = self.runs.iter().find(|it| it.stored.number == number)?;
        let works = moment.run.record.works.len();
        (work.is_none_or(|work: usize| work < works)).then_some((moment, work))
    }

    fn work_of(&self, row: &str) -> Option<(&Moment, usize)> {
        let (moment, work) = self.run_of(row)?;
        Some((moment, work?))
    }

    /// The workflow that a row is of.
    fn workflow_of(&self, row: &str) -> Option<&Workflow> {
        self.found_of(row)?.read.as_ref().ok()
    }

    /// The same, also when it cannot be read.
    fn found_of(&self, row: &str) -> Option<&Found> {
        let name = row.strip_prefix(WORKFLOW)?;
        self.found.iter().find(|found| found.name == name)
    }

    fn run_details(&self, moment: &Moment) -> Vec<PagePart> {
        let run = &moment.run;
        let state = standing(run.state());
        let mut parts = vec![PagePart::Field {
            name: "State".to_owned(),
            value: match state {
                WorkflowState::Blocked => "Needs your input".to_owned(),
                _ => capitalized(&state.to_string()),
            },
            tone: run_mark(state).tone,
        }];
        if let Some(reason) = run.reason() {
            parts.push(PagePart::field("Why", self.clean(&capitalized(reason))));
        }
        parts.push(PagePart::field("Time and cost", show::spent(moment)));
        parts.push(PagePart::field("Steps", show::progress(run)));
        if !run.inputs().is_empty() {
            parts.push(PagePart::heading("Inputs"));
            for (name, value) in run.inputs() {
                let value = show::brief(&value.text(), 200);
                parts.push(PagePart::field(name, self.clean(&value)));
            }
        }
        parts
    }

    fn work_details(&self, moment: &Moment, work: usize) -> Vec<PagePart> {
        let run = &moment.run;
        let record = &run.record.works[work];
        let kind = &run.step(work).kind;
        let told = moment.stored.steps.get(&work);
        let (sign, word) = mark(record.state, Does::of(kind));
        let took = self.took(moment, work);
        let word = match record.state {
            Progress::LeftOut if took.is_some() => "Stopped",
            _ => word,
        };
        let mut parts = vec![PagePart::Field {
            name: "State".to_owned(),
            value: word.to_owned(),
            tone: sign.tone,
        }];
        if let Some(time) = took {
            parts.push(PagePart::field("Time", time));
        }
        let why = run.why(work);
        if !why.is_empty() {
            let about = match record.state {
                Progress::Failed => "What went wrong",
                _ => "Why",
            };
            parts.push(PagePart::heading(about));
            parts.push(PagePart::text(self.clean(&why)));
        }
        if moment.repairs().contains(&work) {
            parts.push(PagePart::note(match kind {
                Kind::Ask { .. } => {
                    "It has no answer. r asks you again, s goes on without one. The others don't \
                     wait."
                }
                _ => {
                    "The session was told and can repair it. You can too: r runs it again, s goes \
                     on without it. The others don't wait."
                }
            }));
        }
        match kind {
            Kind::Group { .. } | Kind::Uses { .. } => {
                if let Some(line) = told.and_then(|told| told.line.as_deref()) {
                    parts.push(PagePart::text(""));
                    parts.push(PagePart::Command {
                        text: self.clean(line),
                    });
                }
                let inside = show::rows_in(run, work);
                parts.push(PagePart::heading("Steps"));
                parts.extend(inside.into_iter().map(|row| {
                    let name = self.clean(&row.title());
                    PagePart::field(name, show::state(row.state))
                }));
            }
            Kind::Command { .. } => {
                if let Some(line) = told.and_then(|told| told.line.as_deref()) {
                    parts.push(PagePart::text(""));
                    parts.push(PagePart::Command {
                        text: self.clean(line),
                    });
                }
            }
            Kind::Ask { choices, .. } => {
                if let Some(question) = told.and_then(|told| told.task.as_deref()) {
                    parts.push(PagePart::heading("Question"));
                    parts.push(PagePart::text(self.clean(&show::brief_lines(question, 20))));
                    parts.push(PagePart::field("Choices", choices.join(", ")));
                }
            }
            Kind::Agent { .. } => {
                if let Some(task) = told.and_then(|told| told.task.as_deref()) {
                    parts.push(PagePart::heading("Task"));
                    parts.push(PagePart::text(self.clean(&show::brief(task, 200))));
                }
            }
        }
        let results = show::results(&record.results);
        if !results.is_empty() {
            parts.push(PagePart::heading("Results"));
            parts.push(PagePart::text(self.clean(&show::brief_lines(&results, 8))));
        }
        parts.extend(self.preview(moment, work, told));
        parts
    }

    /// The last lines of what an agent or a command did.
    fn preview(&self, moment: &Moment, work: usize, told: Option<&Told>) -> Vec<PagePart> {
        let is_live = moment.goes_on();
        let heard = self.heard.get(&work).filter(|_| is_live);
        let (title, text) = match (&moment.run.step(work).kind, heard) {
            (Kind::Group { next: None, .. } | Kind::Uses { .. } | Kind::Ask { .. }, _) => {
                return Vec::new();
            }
            (Kind::Group { .. }, _) if told.is_none_or(|told| told.said.is_none()) => {
                return Vec::new();
            }
            (Kind::Command { .. } | Kind::Group { .. }, _) => {
                ("Output", printed(moment, work, told))
            }
            (Kind::Agent { .. }, Some(heard)) => ("Transcript", heard.as_str()),
            (Kind::Agent { .. }, None) => {
                let said = told.and_then(|told| told.said.as_deref());
                ("Last words", said.unwrap_or_default())
            }
        };
        let is_going = moment.run.record.works[work].state == Progress::Running;
        let text = match end_of(text) {
            text if text.is_empty() && !is_going => return Vec::new(),
            text if text.is_empty() => "Nothing yet".to_owned(),
            text => self.clean(&text),
        };
        vec![
            PagePart::text(""),
            PagePart::Preview {
                title: title.to_owned(),
                text,
            },
        ]
    }

    /// Everything that a command printed and is still known.
    fn output(&self, moment: &Moment, work: usize) -> Vec<PagePart> {
        let told = moment.stored.steps.get(&work);
        let mut parts = Vec::new();
        if let Some(line) = told.and_then(|told| told.line.as_deref()) {
            parts.push(PagePart::Command {
                text: self.clean(line),
            });
            parts.push(PagePart::text(""));
        }
        let why = moment.run.why(work);
        if !why.is_empty() {
            parts.push(PagePart::text(self.clean(&why)));
            parts.push(PagePart::text(""));
        }
        parts.push(match printed(moment, work, told).trim_end() {
            "" => PagePart::note("It has printed nothing."),
            text => PagePart::text(self.clean(text)),
        });
        parts
    }

    /// The same on a page of its own.
    fn output_page(&self, moment: &Moment, work: usize) -> Page {
        let parts = self
            .output(moment, work)
            .into_iter()
            .map(|part| match part {
                // A page of text draws text and nothing else.
                PagePart::Command { text } => PagePart::text(format!("$ {text}")),
                other => other,
            });
        let title = self.clean(&show::titled(&moment.run, work));
        Page::parts(title, parts.collect())
    }

    fn workflow_details(&self, found: &Found) -> Vec<PagePart> {
        let workflow = match &found.read {
            Ok(workflow) => workflow,
            Err(wrong) => {
                let mut parts = vec![PagePart::text("It cannot be started:")];
                parts.extend(
                    wrong
                        .iter()
                        .map(|wrong| PagePart::text(self.clean(&wrong.text))),
                );
                return parts;
            }
        };
        let mut parts = vec![
            PagePart::text(self.clean(&workflow.description)),
            PagePart::text(""),
            PagePart::field("Start it with", format!("/{}", workflow.name)),
            PagePart::field("From", found.scope.as_str()),
            PagePart::field("Limits", limits(&workflow.limits)),
        ];
        if !workflow.inputs.is_empty() {
            parts.push(PagePart::heading("Inputs"));
        }
        for input in &workflow.inputs {
            let about = match (&input.default, input.optional) {
                (Some(default), _) => format!("{} (default {})", input.about, default.text()),
                (None, true) => format!("{} (optional)", input.about),
                (None, false) => input.about.clone(),
            };
            parts.push(PagePart::field(&input.field.name, self.clean(&about)));
        }
        parts.push(PagePart::heading("Steps"));
        parts.push(PagePart::text(self.clean(&steps(workflow))));
        parts
    }
}

fn steps(workflow: &Workflow) -> String {
    let mut lines = Vec::new();
    outline(&workflow.steps, 0, &mut lines);
    lines.join("\n")
}

/// What a command printed: so far while it runs, and at its end after that.
fn printed<'a>(moment: &'a Moment, work: usize, told: Option<&'a Told>) -> &'a str {
    let said = told.and_then(|told| told.said.as_deref());
    let tail = moment.tails.get(&work).map(String::as_str);
    said.or(tail).unwrap_or_default()
}

impl BrowserSource for Screen {
    fn read(&self, row: usize, sheet: Sheet) -> Vec<PagePart> {
        match self.about.get(row) {
            None | Some(About::Nothing) => Vec::new(),
            Some(About::Run(run)) => self.run_details(&self.runs[*run]),
            Some(About::Work(run, work)) => match sheet {
                Sheet::Whole => self.output(&self.runs[*run], *work),
                _ => self.work_details(&self.runs[*run], *work),
            },
            Some(About::Step(_, step)) => {
                let (sign, word) = mark(step.state, Does::Agent);
                vec![PagePart::Field {
                    name: "State".to_owned(),
                    value: word.to_owned(),
                    tone: sign.tone,
                }]
            }
            Some(About::Workflow(at)) => self.workflow_details(&self.found[*at]),
        }
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let says = |row: &usize| {
            let parts = self.read(*row, Sheet::Details);
            let has = |said: &str| said.to_lowercase().contains(&text);
            has(&self.rows[*row].text)
                || parts.iter().any(|part| match part {
                    PagePart::Text { text, .. }
                    | PagePart::Command { text }
                    | PagePart::Preview { text, .. } => has(text),
                    PagePart::Field { name, value, .. } => has(name) || has(value),
                    _ => false,
                })
        };
        let rows = (0..self.rows.len()).filter(|row| self.about[*row] != About::Nothing);
        rows.filter(says).collect()
    }
}

#[cfg(test)]
mod tests;
