//! What starts next.

use std::collections::{BTreeMap, BTreeSet};

use crate::condition::{Condition, Operand};
use crate::file::{Kind, Repeat, Step, Then};
use crate::plan::{From, Plan, at_once_many};
use crate::value::Value;

use super::grow::Grows;
use super::see::{Place, View, by_entry};
use super::{Action, Given, Lane, Progress, Record, Run, STEPS_MAX, State, Tree, Work, together};

/// Why a run that is not [paused](State::is_paused) cannot be resumed.
pub(crate) const NOT_PAUSED: &str = "it is not interrupted, so there is nothing to resume";

impl Run {
    /// Start everything that can start, and get what has to be done for it.
    pub fn advance(&mut self) -> Vec<Action> {
        if self.record.state.goes_on() && self.record.unprepared {
            if std::mem::replace(&mut self.is_preparing, true) {
                return Vec::new();
            }
            // What is to start waits with the rest.
            return vec![Action::Prepare];
        }
        if self.record.state.goes_on() {
            let plan = Plan::new(&self.workflow);
            let mut next = Next {
                plan: &plan,
                inputs: &self.inputs,
                record: &mut self.record,
                actions: &mut self.actions,
                changed: true,
            };
            next.settle();
        }
        // One that was started and stopped in the same go never has to begin.
        let actions = std::mem::take(&mut self.actions);
        let stopped: BTreeSet<_> = actions.iter().filter_map(stops).collect();
        let started: BTreeSet<_> = actions.iter().filter_map(starts).collect();
        let both = |work: usize| stopped.contains(&work) && started.contains(&work);
        let mut actions = actions;
        actions.retain(|action| {
            let of = starts(action).or_else(|| stops(action));
            !of.is_some_and(both)
        });
        actions
    }

    /// Whether it waits for its folders to be prepared.
    pub(crate) fn is_preparing(&self) -> bool {
        self.record.state.goes_on() && self.is_preparing
    }

    /// Go on, now that the folders of the workflow are prepared.
    pub(crate) fn prepared(&mut self) -> Vec<Action> {
        self.is_preparing = false;
        self.record.unprepared = false;
        self.advance()
    }

    /// End it, because its folders cannot be prepared.
    pub(crate) fn not_prepared(&mut self, reason: &str) -> Vec<Action> {
        match self.is_preparing() {
            true => self.end(State::Failed, reason),
            false => Vec::new(),
        }
    }

    /// End it, with everything that works.
    pub fn stop(&mut self, reason: &str) -> Vec<Action> {
        self.end(State::Stopped, reason)
    }

    /// Cut off everything that works, so that the run can go on later.
    pub(crate) fn pause(&mut self, state: State, reason: &str) -> Vec<Action> {
        if !self.record.state.goes_on() {
            return Vec::new();
        }
        self.record.state = state;
        self.record.reason = Some(reason.to_owned());
        // What waited for the folders is started anew.
        self.is_preparing = false;
        self.actions.clear();
        let mut working = self.working();
        for work in &working {
            self.record.cut(*work, Progress::Interrupted);
        }
        // A script is asked again when the run goes on.
        for work in self.record.asked() {
            self.record.works[work].grows = self.record.works[work].grows.take().map(|grows| {
                working.push(work);
                Grows {
                    asked: false,
                    heard: None,
                    ..grows
                }
            });
        }
        working.into_iter().map(Action::Stop).collect()
    }

    /// Go on after a [`pause`](Self::pause): what was cut off starts again, as the same time
    /// that its step ran.
    ///
    /// # Errors
    ///
    /// When the run is not paused.
    pub(crate) fn resume(&mut self) -> Result<Vec<Action>, String> {
        if !self.record.state.is_paused() {
            return Err(NOT_PAUSED.to_owned());
        }
        self.record.state = State::Running;
        self.record.reason = None;
        // Its folders may be gone since.
        self.record.unprepared = self.workflow.is_prepared_first();
        let works = 0..self.record.works.len();
        let cut = works.filter(|at| self.record.works[*at].state == Progress::Interrupted);
        let cut: Vec<usize> = cut.collect();
        for work in &cut {
            self.record.cut(*work, Progress::Running);
        }
        self.actions.extend(cut.into_iter().map(Action::Start));
        // Nobody may be looking at these any more.
        let lanes = self.record.stages.iter_mut().flat_map(|it| &mut it.lanes);
        let closing = lanes.filter(|lane| lane.tree == Tree::Closing);
        self.actions.extend(closing.filter_map(Lane::close));
        Ok(self.advance())
    }

    fn end(&mut self, state: State, reason: &str) -> Vec<Action> {
        if self.record.state.goes_on() || self.record.state.is_paused() {
            self.is_preparing = false;
            self.actions.clear();
            let stopped = self.record.end(state, reason);
            return stopped.into_iter().map(Action::Stop).collect();
        }
        Vec::new()
    }
}

fn starts(action: &Action) -> Option<usize> {
    match action {
        Action::Start(work) | Action::Decide(work) => Some(*work),
        Action::Prepare | Action::Stop(_) | Action::Close(_) => None,
    }
}

fn stops(action: &Action) -> Option<usize> {
    match action {
        Action::Stop(work) => Some(*work),
        Action::Prepare | Action::Start(_) | Action::Decide(_) | Action::Close(_) => None,
    }
}

impl Record {
    /// Say of an agent or command, and of the lane that it is in, that it was cut off or that
    /// it works again.
    fn cut(&mut self, work: usize, state: Progress) {
        let Work { stage, lane, .. } = self.works[work];
        self.works[work].state = state;
        self.stages[stage].lanes[lane].state = state;
    }

    /// End the run, and get the agents and commands that worked.
    pub(super) fn end(&mut self, state: State, reason: &str) -> Vec<usize> {
        self.state = state;
        self.reason = Some(reason.to_owned());
        let tops = self.tops.clone();
        tops.into_iter()
            .flat_map(|stage| self.leave(stage, reason))
            .collect()
    }

    /// Leave out what of `stage` has not ended, and get the agents and commands that worked.
    pub(super) fn leave(&mut self, stage: usize, reason: &str) -> Vec<usize> {
        let mut stopped = Vec::new();
        for lane in 0..self.stages[stage].lanes.len() {
            stopped.extend(self.leave_lane(stage, lane, reason));
        }
        let stage = &mut self.stages[stage];
        if matches!(stage.state, Progress::Waiting | Progress::Running) {
            stage.state = Progress::LeftOut;
        }
        stopped
    }

    fn leave_lane(&mut self, stage: usize, lane: usize, reason: &str) -> Vec<usize> {
        let at = &mut self.stages[stage].lanes[lane];
        // One that has failed and waits for a repair stays as it is, so that it is not hidden.
        let open = [Progress::Waiting, Progress::Running, Progress::Interrupted];
        if open.contains(&at.state) {
            at.state = Progress::LeftOut;
        }
        let last = at.tries.last().and_then(|rounds| rounds.last()).copied();
        last.map_or_else(Vec::new, |work| self.leave_work(work, reason))
    }

    pub(super) fn leave_work(&mut self, at: usize, reason: &str) -> Vec<usize> {
        let is_leaf = self.works[at].is_leaf();
        let work = &mut self.works[at];
        let state = work.state;
        match state {
            Progress::Running | Progress::Interrupted => {
                work.state = Progress::LeftOut;
                work.reason = Some(reason.to_owned());
            }
            // What such a group had started works on while it waits for a repair.
            Progress::Failed if work.grows.is_some() => {}
            _ => return Vec::new(),
        }
        if is_leaf {
            // Nothing of one that was cut off works any more.
            return Vec::from_iter((state == Progress::Running).then_some(at));
        }
        let grows = work.grows.as_mut();
        let was_asked = grows.is_some_and(|grows| std::mem::take(&mut grows.asked));
        let mut stopped = Vec::from_iter(was_asked.then_some(at));
        for stage in work.stages.clone() {
            stopped.extend(self.leave(stage, reason));
        }
        stopped
    }
}

/// One go through the run.
struct Next<'a> {
    plan: &'a Plan<'a>,
    inputs: &'a BTreeMap<String, Value>,
    record: &'a mut Record,
    actions: &'a mut Vec<Action>,
    changed: bool,
}

impl Next<'_> {
    fn view(&self) -> View<'_> {
        View {
            plan: self.plan,
            inputs: self.inputs,
            record: self.record,
        }
    }

    fn step(&self, stage: usize) -> &Step {
        self.plan.nodes[self.record.stages[stage].step].step
    }

    fn ended(&self) -> bool {
        !self.record.state.goes_on()
    }

    fn settle(&mut self) {
        while self.changed && !self.ended() {
            self.changed = false;
            let tops = self.record.tops.clone();
            if self.stages(&tops, false) && !self.ended() {
                self.record.state = State::Finished;
            }
        }
        if self.ended() {
            return;
        }
        let works = self.record.works.iter();
        let working = works
            .filter(|work| work.is_leaf())
            .filter(|work| work.state == Progress::Running)
            .any(|work| !matches!(self.step(work.stage).kind, Kind::Ask { .. }));
        let mut lanes = self.record.stages.iter().flat_map(|stage| &stage.lanes);
        let is_closing = lanes.any(Lane::is_closing);
        self.record.state = if working || is_closing || !self.record.asked().is_empty() {
            State::Running
        } else {
            State::Blocked
        };
    }

    /// Go through stages, and say whether all of them have ended.
    fn stages(&mut self, stages: &[usize], together: bool) -> bool {
        let mut all = true;
        for stage in stages {
            let ended = self.stage(*stage);
            all &= ended;
            if self.ended() || (!ended && !together) {
                return false;
            }
        }
        all
    }

    fn stage(&mut self, at: usize) -> bool {
        if self.record.stages[at].state == Progress::Waiting {
            self.open(at);
        }
        if self.record.stages[at].state != Progress::Running {
            return true;
        }
        let step = self.step(at);
        let many = at_once_many(step);
        let most = match &step.at_once {
            Some(count) => self.view().count(count, self.record.stages[at].inside),
            None => usize::MAX,
        };
        let stop_when = step.stop_when.clone();
        let (mut all, mut early) = (true, false);
        for lane in 0..self.record.stages[at].lanes.len() {
            if self.record.stages[at].lanes[lane].state == Progress::Waiting {
                let lanes = self.record.stages[at].lanes.iter();
                let working = lanes.filter(|lane| lane.state == Progress::Running);
                if working.count() >= most {
                    all = false;
                    continue;
                }
            }
            all &= self.lane(at, lane);
            if self.ended() {
                return false;
            }
        }
        // One whose worktree is looked at has done its work, which is not thrown away.
        let is_closing = self.record.stages[at].lanes.iter().any(Lane::is_closing);
        if let Some(condition) = stop_when
            && !all
            && !is_closing
            && self.holds_over(at, &condition)
        {
            let left = self.record.leave(at, "it was not needed any more");
            self.actions.extend(left.into_iter().map(Action::Stop));
            if !many && !self.finish_group(at) {
                return false;
            }
            (all, early) = (true, true);
        }
        if all && self.record.stages[at].state == Progress::Running || early {
            self.changed = true;
            self.record.stages[at].state = Progress::Finished;
        }
        all
    }

    /// A group that was ended early has finished with what its steps gave. It says no while
    /// its worktree is looked at.
    fn finish_group(&mut self, stage: usize) -> bool {
        let has_tree = self.step(stage).worktree;
        let at = &mut self.record.stages[stage];
        let lane = &mut at.lanes[0];
        lane.state = Progress::Finished;
        if let Some(work) = lane.tries.last().and_then(|rounds| rounds.last()) {
            self.record.works[*work].state = Progress::Finished;
        }
        if has_tree {
            at.state = Progress::Running;
            self.actions.extend(lane.close());
        }
        !has_tree
    }

    fn holds_over(&self, stage: usize, condition: &Condition) -> bool {
        let Self { record, .. } = self;
        let place = Place {
            from: From::Inside(record.stages[stage].step, true),
            work: record.stages[stage].inside,
            lane: None,
            stage: Some(stage),
        };
        self.view().holds(condition, place)
    }

    /// Decide whether a stage runs, and for what.
    fn open(&mut self, at: usize) {
        self.changed = true;
        let step = self.step(at);
        let from = From::Step(self.record.stages[at].step);
        let place = Place {
            from,
            work: self.record.stages[at].inside,
            lane: None,
            stage: Some(at),
        };
        let view = self.view();
        let one_by_one = by_entry(step);
        if let Some(when) = &step.when
            && !one_by_one
            && !view.holds(when, place)
        {
            self.record.stages[at].state = Progress::Skipped;
            return;
        }
        let entries: Vec<Option<Given>> = match (&step.each, &step.repeat) {
            // One more than a run can start, so that it ends as one with too many does.
            (Some(each), _) => {
                let entries = view.entries(each, place).into_iter();
                entries.take(STEPS_MAX + 1).map(Some).collect()
            }
            (None, Some(Repeat::Times { count, .. })) if at_once_many(step) => {
                vec![None; view.count(count, place.work).min(STEPS_MAX + 1)]
            }
            _ => vec![None],
        };
        let when = step.when.clone().filter(|_| one_by_one);
        let stage = &mut self.record.stages[at];
        stage.state = Progress::Running;
        stage.lanes = entries.into_iter().map(Lane::new).collect();
        let Some(when) = when else {
            return;
        };
        for lane in 0..self.record.stages[at].lanes.len() {
            let place = Place {
                lane: Some((at, lane)),
                ..place
            };
            if !self.view().holds(&when, place) {
                self.record.stages[at].lanes[lane].state = Progress::Skipped;
            }
        }
    }

    /// Go on with a lane, and say whether it has ended.
    fn lane(&mut self, stage: usize, lane: usize) -> bool {
        loop {
            let at = &self.record.stages[stage].lanes[lane];
            match at.state {
                Progress::Waiting | Progress::Running => {}
                Progress::Failed => return at.passed_over,
                _ => return true,
            }
            match at.tree {
                Tree::Open => {}
                Tree::Closing => return false,
                Tree::Closed(_) => {
                    self.finish_lane(stage, lane);
                    return true;
                }
            }
            let last = at.tries.last().and_then(|rounds| rounds.last()).copied();
            let Some(work) = last else {
                if self.start(stage, lane) {
                    continue;
                }
                return false;
            };
            if self.record.works[work].state == Progress::Running {
                self.group(work);
                if self.ended() {
                    return false;
                }
            }
            match self.record.works[work].state {
                Progress::Running => return false,
                Progress::Failed => {
                    let reason = self.record.works[work].reason.clone();
                    self.fail(stage, lane, &reason.unwrap_or_default());
                }
                Progress::LeftOut => return true,
                _ => self.round(stage, lane),
            }
            if self.ended() {
                return false;
            }
        }
    }

    /// Start the next round of a lane. It says no when the run has ended instead.
    fn start(&mut self, stage: usize, lane: usize) -> bool {
        let step = self.record.stages[stage].step;
        let works = self.record.works.iter();
        let leaves = works.filter(|work| work.is_leaf()).count();
        let is_leaf = self.step(stage).steps().is_empty();
        if is_leaf && leaves >= STEPS_MAX {
            let reason = format!("it has started {STEPS_MAX} steps, which is the most of one run");
            self.end(&reason);
            return false;
        }
        let works = self.record.works.iter();
        let before = works.filter(|work| self.record.stages[work.stage].step == step);
        let number = u32::try_from(before.count() + 1).unwrap_or(u32::MAX);
        let at = self.record.works.len();
        let mut work = Work::new(stage, lane, number);
        let refused = match self.given(stage, lane) {
            Ok(given) => {
                work.given = given;
                false
            }
            Err(why) => {
                work.state = Progress::Failed;
                work.reason = Some(why);
                true
            }
        };
        let grows = self.step(stage).next().is_some();
        work.grows = grows.then(Grows::default);
        self.record.works.push(work);
        if !grows && !refused {
            for step in self.plan.nodes[step].below.clone() {
                let inner = self.record.stage(step, Some(at));
                self.record.works[at].stages.push(inner);
            }
        }
        let lane = &mut self.record.stages[stage].lanes[lane];
        lane.state = Progress::Running;
        match lane.tries.last_mut() {
            Some(rounds) => rounds.push(at),
            None => lane.tries.push(vec![at]),
        }
        if is_leaf {
            self.actions.push(Action::Start(at));
        }
        self.changed = true;
        true
    }

    fn end(&mut self, reason: &str) {
        let left = self.record.end(State::Failed, reason);
        self.actions.extend(left.into_iter().map(Action::Stop));
    }

    /// What the workflow is given that a lane runs, if it does run one.
    fn given(&self, stage: usize, lane: usize) -> Result<BTreeMap<String, Given>, String> {
        let at = &self.record.stages[stage];
        let place = Place {
            from: From::Step(at.step),
            work: at.inside,
            lane: Some((stage, lane)),
            stage: Some(stage),
        };
        self.view().handed(at.step, place)
    }

    /// Go on in a group whose steps a script starts, and ask it when there is news for it.
    fn grow(&mut self, work: usize) {
        let stages = self.record.works[work].stages.clone();
        self.stages(&stages, true);
        if self.ended() {
            return;
        }
        let over = stages
            .iter()
            .filter(|at| self.record.stages[**at].is_over());
        let over = over.count();
        let Some(grows) = &mut self.record.works[work].grows else {
            return;
        };
        if grows.asked {
            return;
        }
        if grows.heard != Some(over) {
            (grows.asked, grows.heard) = (true, Some(over));
            self.actions.push(Action::Decide(work));
            self.changed = true;
            return;
        }
        let Some(results) = grows.finish.clone().filter(|_| over == stages.len()) else {
            return;
        };
        self.record.works[work].results = results;
        self.finish(work);
        let at = self.record.stages[self.record.works[work].stage].step;
        if let Some(Repeat::Until { until, .. }) = &self.plan.nodes[at].step.repeat {
            let place = Place {
                from: From::Inside(at, false),
                work: Some(work),
                lane: None,
                stage: None,
            };
            let held = self.view().holds(until, place);
            self.record.works[work].held = Some(held);
        }
    }

    /// Go on inside a group.
    fn group(&mut self, work: usize) {
        if self.record.works[work].grows.is_some() {
            return self.grow(work);
        }
        let stages = self.record.works[work].stages.clone();
        if stages.is_empty() {
            return;
        }
        let stage = self.record.works[work].stage;
        let at = self.record.stages[stage].step;
        let step = self.plan.nodes[at].step;
        let together = together(&step.kind);
        let Some(Repeat::Until {
            until, in_a_row, ..
        }) = &step.repeat
        else {
            if self.stages(&stages, together) {
                self.finish(work);
            }
            return;
        };
        // With `in a row` the whole round runs. Otherwise only the steps that the condition
        // names are waited for, and those before them.
        let judged = if together || *in_a_row > 1 {
            stages.len()
        } else {
            self.named(work, until) + 1
        };
        if self.record.works[work].held.is_none() {
            if !self.stages(&stages[..judged], together) {
                return;
            }
            let place = Place {
                from: From::Inside(at, false),
                work: Some(work),
                lane: None,
                stage: None,
            };
            let held = self.view().holds(until, place);
            self.record.works[work].held = Some(held);
        }
        let over = match self.record.works[work].held {
            Some(true) if *in_a_row == 1 => true,
            _ => self.is_last_round(work),
        };
        if over {
            for stage in &stages[judged..] {
                self.record.leave(*stage, "the round had ended");
            }
        } else if !self.stages(&stages[judged..], together) {
            return;
        }
        self.finish(work);
    }

    /// A group has finished, unless a failure in it has ended it meanwhile.
    fn finish(&mut self, work: usize) {
        let work = &mut self.record.works[work];
        if work.state == Progress::Running {
            work.state = Progress::Finished;
        }
    }

    /// The last of the steps directly in the group `work` that `condition` names, or has below
    /// it.
    fn named(&self, work: usize, condition: &Condition) -> usize {
        let stages = &self.record.works[work].stages;
        let below: Vec<usize> = stages
            .iter()
            .map(|at| self.record.stages[*at].step)
            .collect();
        let terms = condition.terms.iter();
        let named = terms.filter_map(|term| match &term.left {
            Operand::Result(reference) => {
                let from = self.record.stages[self.record.works[work].stage].step;
                let step = self.plan.named(&reference.step, from).ok()?;
                let to = self
                    .plan
                    .gives(step, &reference.result)
                    .map_or(step, |to| to.0);
                let mut around = self.plan.around(to);
                around.find_map(|step| below.iter().position(|below| *below == step))
            }
            _ => None,
        });
        named.max().unwrap_or(below.len() - 1)
    }

    fn is_last_round(&self, work: usize) -> bool {
        let Work { stage, lane, .. } = self.record.works[work];
        let tries = &self.record.stages[stage].lanes[lane].tries;
        let rounds = tries.last().map_or(0, Vec::len);
        match &self.step(stage).repeat {
            Some(Repeat::Until { most, .. }) => {
                rounds >= self.view().count(most, self.record.stages[stage].inside)
            }
            _ => false,
        }
    }

    /// Decide what follows a round that has finished.
    fn round(&mut self, stage: usize, lane: usize) {
        let step = self.step(stage);
        let inside = self.record.stages[stage].inside;
        let rounds = self.record.stages[stage].lanes[lane].tries.last();
        let rounds = rounds.cloned().unwrap_or_default();
        match &step.repeat {
            Some(Repeat::Times { count, .. }) if !at_once_many(step) => {
                if rounds.len() < self.view().count(count, inside) {
                    self.start(stage, lane);
                    return;
                }
            }
            Some(Repeat::Until { most, in_a_row, .. }) => {
                let mut latest = rounds.iter().rev();
                let held = latest.position(|round| self.record.works[*round].held != Some(true));
                let held = held.unwrap_or(rounds.len());
                if held < *in_a_row as usize {
                    if rounds.len() < self.view().count(most, inside) {
                        self.start(stage, lane);
                    } else {
                        self.record.stages[stage].lanes[lane].ran_out = true;
                        let reason =
                            format!("its condition did not hold in {} rounds", rounds.len());
                        self.fail(stage, lane, &reason);
                    }
                    return;
                }
            }
            _ => {}
        }
        self.finish_lane(stage, lane);
    }

    fn finish_lane(&mut self, stage: usize, lane: usize) {
        let step = self.step(stage);
        let (has_tree, keep_if) = (step.worktree, step.keep_if.clone());
        self.changed = true;
        let at = &mut self.record.stages[stage].lanes[lane];
        if has_tree && at.tree == Tree::Open {
            self.actions.extend(at.close());
            return;
        }
        at.state = Progress::Finished;
        let Some(condition) = keep_if else {
            return;
        };
        let place = Place {
            from: From::Inside(self.record.stages[stage].step, false),
            work: self.record.stages[stage].inside,
            lane: Some((stage, lane)),
            stage: Some(stage),
        };
        let kept = self.view().holds(&condition, place);
        self.record.stages[stage].lanes[lane].kept = Some(kept);
    }

    /// Stop what the script of a group had started that has failed.
    fn halt(&mut self, stage: usize, lane: usize, reason: &str) {
        let tries = &self.record.stages[stage].lanes[lane].tries;
        if let Some(work) = tries.last().and_then(|rounds| rounds.last()).copied() {
            let left = self.record.leave_work(work, reason);
            self.actions.extend(left.into_iter().map(Action::Stop));
        }
    }

    /// A try has failed. Another follows, or what `retry` says, here or on a group around it.
    fn fail(&mut self, stage: usize, lane: usize, reason: &str) {
        self.changed = true;
        let retry = self.step(stage).retry;
        let is_waited_for = !matches!(retry.map(|retry| retry.then), Some(Then::Skip | Then::Stop));
        let tries = self.record.stages[stage].lanes[lane].tries.len();
        let has_more = tries <= retry.map_or(0, |retry| retry.times as usize);
        if has_more || !is_waited_for {
            self.halt(stage, lane, reason);
        }
        let at = &mut self.record.stages[stage].lanes[lane];
        if at.tries.len() <= retry.map_or(0, |retry| retry.times as usize) {
            at.tries.push(Vec::new());
            at.ran_out = false;
            self.start(stage, lane);
            return;
        }
        at.state = Progress::Failed;
        let name = &self.step(stage).name;
        match retry.map(|retry| retry.then) {
            Some(Then::Skip) => {
                let keeps = self.step(stage).keep_if.is_some();
                let at = &mut self.record.stages[stage].lanes[lane];
                at.pass_over(keeps);
            }
            Some(Then::Stop) => {
                let reason = format!("{name} has failed: {reason}");
                self.end(&reason);
            }
            // The script hears of it and says what follows.
            Some(Then::Wait) | None if self.record.is_grown(stage) => {
                self.halt(stage, lane, reason);
                self.record.stages[stage].lanes[lane].passed_over = true;
                let left = self.record.leave(stage, reason);
                self.actions.extend(left.into_iter().map(Action::Stop));
                self.record.stages[stage].state = Progress::Failed;
            }
            Some(Then::Wait) | None => {
                let reason = format!("{name} has failed: {reason}");
                let mut groups = self.record.groups(stage);
                let group = groups.find(|work| {
                    let stage = self.record.works[*work].stage;
                    self.step(stage).retry.is_some() || self.record.is_grown(stage)
                });
                drop(groups);
                let Some(group) = group else {
                    return;
                };
                let left = self.record.leave_work(group, &reason);
                self.actions.extend(left.into_iter().map(Action::Stop));
                self.record.works[group].state = Progress::Failed;
            }
        }
    }
}

impl Lane {
    fn new(entry: Option<Given>) -> Self {
        Self {
            entry,
            state: Progress::Waiting,
            tries: Vec::new(),
            passed_over: false,
            ran_out: false,
            kept: None,
            tree: Tree::Open,
        }
    }

    /// Go on without it, although it has failed. It still counts as one that was started and
    /// gave nothing, unless its step only `keeps` some.
    pub(super) fn pass_over(&mut self, keeps: bool) {
        self.passed_over = true;
        self.kept = keeps.then_some(false);
    }

    fn is_closing(&self) -> bool {
        self.state == Progress::Running && self.tree == Tree::Closing
    }
}

impl Work {
    fn new(stage: usize, lane: usize, number: u32) -> Self {
        Self {
            stage,
            lane,
            number,
            state: Progress::Running,
            results: BTreeMap::new(),
            reason: None,
            stages: Vec::new(),
            held: None,
            given: BTreeMap::new(),
            grows: None,
        }
    }
}
