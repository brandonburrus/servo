//! A run, or a workflow that does not run, as a diagram: a box for each agent and command, a
//! frame around each group, and an arrow from each step to the next.

use std::collections::BTreeMap;
use std::ptr;
use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::workflow_title;
use servo_agent_plugin_sdk::{
    BrowserCell, Diagram, DiagramBox, DiagramEnd, DiagramGroup, DiagramKind, DiagramLink,
    PageAction, PageKey, Role,
};

use super::{Does, FOLD, OPEN, REDO, SKIP, STOP, Screen, definition, end_of, id, mark, printed};
use crate::file::{Count, Kind, Repeat, Step, Workflow};
use crate::live::Moment;
use crate::run::{Progress, together};
use crate::show;
use crate::start::notes;

/// More boxes than this are folded at first, so that each step is one box.
const BOXES_MAX: usize = 20;

/// The longest text of a box that says what a step is.
const KIND_MAX: usize = 30;

/// The states in the order that a folded box counts them.
const COUNTED: [Progress; 6] = [
    Progress::Finished,
    Progress::Running,
    Progress::Interrupted,
    Progress::Failed,
    Progress::Skipped,
    Progress::LeftOut,
];

/// One entry of a stage, or its only one, by the stage and the lane.
type Lane = (usize, usize);

struct Chart<'a> {
    screen: &'a Screen,
    /// The run, unless it is a workflow that does not run.
    moment: Option<&'a Moment>,
    folds: bool,
    /// Whether a step has several entries, so that folding makes a difference.
    has_many: bool,
    repairs: Vec<usize>,
    boxes: Vec<DiagramBox>,
    groups: Vec<DiagramGroup>,
    links: Vec<DiagramLink>,
}

/// The diagram of `workflow` as it is written, which nothing can be done on.
pub(crate) fn plan(workflow: &Workflow) -> Diagram {
    // The names and the lines of the file are all that is on it.
    let screen = Screen::new(
        Vec::new(),
        Arc::default(),
        BTreeMap::new(),
        Arc::new(str::to_owned),
    );
    screen.outline(workflow)
}

impl Screen {
    /// The diagram of a run. Without a word about it, many boxes are folded.
    pub(super) fn chart(&self, moment: &Moment, folds: Option<bool>) -> (Diagram, bool) {
        let workflow = moment.run.workflow();
        let folds = folds.unwrap_or_else(|| {
            let whole = self.drawn(workflow, Some(moment), false);
            whole.boxes.len() > BOXES_MAX
        });
        let chart = self.drawn(workflow, Some(moment), folds);
        let mut actions = Vec::new();
        if chart.has_many {
            let label = if folds { "Unfold" } else { "Fold" };
            actions.push(PageAction::new(FOLD, Some(PageKey::Letter('f')), label));
        }
        if moment.goes_on() {
            let key = Some(PageKey::Letter('x'));
            actions.push(PageAction::new(STOP, key, "Stop the run"));
        }
        actions.push(definition());
        (chart.done(workflow).with_actions(actions), folds)
    }

    /// The diagram of a workflow that does not run.
    pub(crate) fn outline(&self, workflow: &Workflow) -> Diagram {
        let chart = self.drawn(workflow, None, true);
        chart.done(workflow).with_actions(vec![definition()])
    }

    fn drawn<'a>(
        &'a self,
        workflow: &'a Workflow,
        moment: Option<&'a Moment>,
        folds: bool,
    ) -> Chart<'a> {
        let mut chart = Chart {
            screen: self,
            moment,
            folds,
            has_many: false,
            repairs: moment.map(Moment::repairs).unwrap_or_default(),
            boxes: Vec::new(),
            groups: Vec::new(),
            links: Vec::new(),
        };
        let tops = moment.map(|moment| moment.run.record.tops.as_slice());
        chart.steps(&workflow.steps, tops.unwrap_or_default(), None, true);
        chart
    }
}

impl Chart<'_> {
    fn done(self, workflow: &Workflow) -> Diagram {
        // Where the person most likely wants to look.
        let state = |wanted: Role, sign: &str| {
            let mut boxes = self.boxes.iter();
            boxes.position(|each| {
                let mut cells = each.state.iter();
                cells.any(|cell| cell.tone == wanted && cell.text.starts_with(sign))
            })
        };
        let start = state(Role::Alert, "✕")
            .or_else(|| state(Role::Agent, "◆"))
            .or_else(|| state(Role::User, "●"));
        Diagram::new(self.boxes, self.groups, self.links)
            .with_start(start.unwrap_or(0))
            .with_workflow(Some(workflow_title(&workflow.name)))
    }

    /// Add `steps`, whose stages are among `stages`, and give back what each one became.
    fn steps(
        &mut self,
        steps: &[Step],
        stages: &[usize],
        inside: Option<usize>,
        in_order: bool,
    ) -> Vec<DiagramEnd> {
        let mut ends: Vec<DiagramEnd> = Vec::new();
        for step in steps {
            let is_its = |stage: &usize| {
                let run = self.moment.map(|moment| &moment.run);
                run.is_some_and(|run| ptr::eq(run.heading(run.record.stages[*stage].step), step))
            };
            let stages: Vec<usize> = stages.iter().copied().filter(is_its).collect();
            let end = self.step(step, &stages, inside);
            if let Some(before) = ends.last().filter(|_| in_order) {
                self.links.push(DiagramLink::new(*before, end));
            }
            ends.push(end);
        }
        ends
    }

    fn step(&mut self, step: &Step, stages: &[usize], inside: Option<usize>) -> DiagramEnd {
        let lanes: Vec<Lane> = match self.moment {
            Some(moment) => {
                let lanes = |stage: &usize| {
                    let count = moment.run.record.stages[*stage].lanes.len();
                    (0..count).map(|lane| (*stage, lane)).collect::<Vec<_>>()
                };
                stages.iter().flat_map(lanes).collect()
            }
            None => Vec::new(),
        };
        self.has_many |= lanes.len() > 1;
        let is_group = matches!(step.kind, Kind::Group { .. } | Kind::Uses { .. });
        let is_apart = !self.folds && lanes.len() > 1;
        if !is_group && !is_apart {
            return self.leaf(step, stages, &lanes, inside);
        }
        let title = self.title(step, &lanes);
        self.groups.push(DiagramGroup::new(title, inside));
        let group = self.groups.len() - 1;
        let each: Vec<&[Lane]> = match is_apart {
            true => lanes.chunks(1).collect(),
            false => vec![&lanes],
        };
        for lanes in each {
            match is_group {
                true => self.inner(step, lanes, group),
                false => {
                    self.leaf(step, stages, lanes, Some(group));
                }
            }
        }
        DiagramEnd::Group(group)
    }

    /// Add the steps of a group as they are in the last round of each of `lanes`.
    fn inner(&mut self, step: &Step, lanes: &[Lane], group: usize) {
        let mut stages = Vec::new();
        if let Some(moment) = self.moment {
            let works = lanes.iter().filter_map(|lane| moment.run.last(*lane));
            stages.extend(works.flat_map(|work| &moment.run.record.works[work].stages));
        }
        let in_order = !together(&step.kind);
        let ends = self.steps(step.steps(), &stages, Some(group), in_order);
        if let (Some(first), Some(last)) = (ends.first(), ends.last())
            && step.repeat.is_some()
            && ends.len() > 1
        {
            self.links.push(DiagramLink::new(*last, *first));
        }
    }

    /// What stands in the frame of a group, or around the entries of a step.
    fn title(&self, step: &Step, lanes: &[Lane]) -> String {
        let name = &step.name;
        let Some(moment) = self.moment.filter(|_| !lanes.is_empty()) else {
            let notes = notes(step);
            return match notes.is_empty() {
                true => name.clone(),
                false => format!("{name}: {}", notes.join(", ")),
            };
        };
        let run = &moment.run;
        if lanes.len() > 1 {
            let state = |lane: &&Lane| run.record.stages[lane.0].lanes[lane.1].state;
            let waits = |lane: &&Lane| {
                matches!(
                    state(lane),
                    Progress::Waiting | Progress::Running | Progress::Failed
                )
            };
            let ended = lanes.len() - lanes.iter().filter(waits).count();
            return format!("{name}: {ended} of {} ended", lanes.len());
        }
        let round = lanes.first().map(|(stage, lane)| {
            let tries = run.record.stages[*stage].lanes[*lane].tries.last();
            tries.map_or(0, Vec::len)
        });
        let count = |count: &Count| match count {
            Count::Fixed(count) => Some(count.to_string()),
            Count::Input(name) => run.inputs().get(name).map(|value| value.text()),
        };
        let most = match &step.repeat {
            Some(Repeat::Times { count: most, .. } | Repeat::Until { most, .. }) => count(most),
            None => return name.clone(),
        };
        match (round, most) {
            (Some(round), Some(most)) if round > 0 => format!("{name}: round {round} of {most}"),
            _ => name.clone(),
        }
    }

    /// Add the box of an agent or a command. With several lanes it says how many there are of
    /// each state.
    fn leaf(
        &mut self,
        step: &Step,
        stages: &[usize],
        lanes: &[Lane],
        inside: Option<usize>,
    ) -> DiagramEnd {
        let own = format!("step {}", self.boxes.len());
        let each = match (self.moment, lanes) {
            (None, _) => {
                let what = match &step.kind {
                    Kind::Command { line } => show::brief(line, KIND_MAX),
                    Kind::Ask { .. } => "asks you".to_owned(),
                    Kind::Uses { name, .. } => format!("{} workflow", workflow_title(name)),
                    _ => "agent".to_owned(),
                };
                let notes = notes(step).into_iter().next();
                let what = notes.filter(|_| step.each.is_some()).unwrap_or(what);
                let kind = match &step.kind {
                    Kind::Command { .. } => DiagramKind::Command,
                    Kind::Ask { .. } => DiagramKind::Question,
                    _ => DiagramKind::Agent,
                };
                DiagramBox::new(own, &step.name)
                    .with_kind(kind)
                    .with_state(vec![BrowserCell::new(
                        show::brief(&what, KIND_MAX),
                        Role::Dim,
                    )])
                    .with_about(BrowserCell::new(self.task(step), Role::Dim))
            }
            (Some(moment), [lane]) => match moment.run.last(*lane) {
                Some(work) => self.work(moment, *lane, work),
                None => self.counted(own, step, &[*lane], Progress::Waiting),
            },
            (Some(moment), _) => {
                let first = stages.first();
                let state = first.map(|stage| moment.run.record.stages[*stage].state);
                self.counted(own, step, lanes, state.unwrap_or(Progress::Waiting))
            }
        };
        self.boxes.push(each.with_inside(inside));
        DiagramEnd::Box(self.boxes.len() - 1)
    }

    /// What a step is there for, in a few words.
    fn task(&self, step: &Step) -> String {
        let text = match &step.kind {
            Kind::Agent { task, .. } => task,
            Kind::Command { line } => line,
            Kind::Ask { question, .. } => question,
            Kind::Group { .. } | Kind::Uses { .. } => return String::new(),
        };
        self.screen.clean(&show::brief(text, 200))
    }

    fn counted(&self, own: String, step: &Step, lanes: &[Lane], none: Progress) -> DiagramBox {
        let does = Does::of(&step.kind);
        let states = lanes.iter().filter_map(|(stage, lane)| {
            Some(self.moment?.run.record.stages[*stage].lanes[*lane].state)
        });
        let states: Vec<Progress> = states.collect();
        let counts = COUNTED.iter().filter_map(|state| {
            let many = states.iter().filter(|other| *other == state).count();
            let (sign, _) = mark(*state, does);
            let text = format!("{}{many}", sign.text);
            (many > 0 && lanes.len() > 1).then(|| BrowserCell::new(text, sign.tone))
        });
        let mut cells: Vec<BrowserCell> = counts.collect();
        let mut about = self.task(step);
        if cells.is_empty() {
            let state = match lanes {
                [_] => states.first().copied().unwrap_or(none),
                _ => none,
            };
            cells.push(mark(state, does).0);
            cells.push(BrowserCell::new(show::state(state), Role::Dim));
        } else {
            about = "f shows each of them in a box of its own.".to_owned();
        }
        DiagramBox::new(own, &step.name)
            .with_state(cells)
            .with_about(BrowserCell::new(about, Role::Dim))
    }

    /// The box of a step that has started.
    fn work(&self, moment: &Moment, (stage, lane): Lane, work: usize) -> DiagramBox {
        let run = &moment.run;
        let screen = self.screen;
        let step = run.step(work);
        let does = Does::of(&step.kind);
        let is_command = does == Does::Command;
        let state = run.record.stages[stage].lanes[lane].state;
        let waits = self.repairs.contains(&work);
        let time = screen.took(moment, work);
        let asks = does == Does::Owner && state == Progress::Running;
        let tone = if asks { Role::Warn } else { Role::Dim };
        let says = match (state, time) {
            _ if asks => "needs your input".to_owned(),
            (Progress::Running | Progress::Finished, Some(time)) => time,
            (state, _) => show::state(state).to_owned(),
        };
        let name = match show::input(run, work) {
            Some(input) => format!("{}: {input}", step.name),
            None => step.name.clone(),
        };
        let mut actions = Vec::new();
        let told = moment.stored.steps.get(&work);
        if told.is_some_and(|told| told.agent.is_some()) || is_command {
            actions.push(PageAction::new(OPEN, Some(PageKey::Enter), "Open"));
        }
        if waits {
            let redo = PageAction::new(REDO, Some(PageKey::Letter('r')), does.redo());
            let skip = PageAction::new(SKIP, Some(PageKey::Letter('s')), "Skip");
            actions.extend([redo, skip]);
        }
        let why = run.why(work);
        let about = match state {
            Progress::Failed => BrowserCell::new(why, Role::Alert),
            _ => {
                let heard = screen.heard.get(&work).filter(|_| moment.goes_on());
                let heard = heard.map(String::as_str);
                let text = end_of(heard.unwrap_or_else(|| printed(moment, work, told)));
                let last = text.lines().last().map(str::to_owned);
                BrowserCell::new(last.unwrap_or_else(|| self.task(step)), Role::Dim)
            }
        };
        let about = BrowserCell::new(screen.clean(&about.text), about.tone);
        DiagramBox::new(id(moment, Some(work)), screen.clean(&name))
            .with_state(vec![mark(state, does).0, BrowserCell::new(says, tone)])
            .with_about(about)
            .with_actions(actions)
    }
}

/// What the page is called.
pub(super) fn title(workflow: &Workflow) -> String {
    format!("{} workflow", workflow_title(&workflow.name))
}

#[cfg(test)]
mod tests;
