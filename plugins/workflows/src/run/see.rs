//! What a name stands for at one place in a run, and whether a condition holds there.

use std::collections::{BTreeMap, BTreeSet};

use crate::condition::{Condition, Many, Operand, Reference, Sign, Term};
use crate::file::{Count, Each, Entries, Input, Kind, Step, With};
use crate::flows::counted;
use crate::plan::{From, Plan, at_once_many};
use crate::template::Piece;
use crate::value::{Type, Value};

use super::{Given, Progress, Record, Run, Work};

/// What stands behind a name. One that gave nothing is `None`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Seen {
    /// One value.
    One(Option<Given>),
    /// One for each entry that was started, in their order.
    Many(Vec<Option<Given>>),
}

/// The place that a name is read at.
#[derive(Clone, Copy)]
pub(super) struct Place {
    /// How the plan sees it.
    pub(super) from: From,
    /// The innermost work around it, which is the reader itself for a text.
    pub(super) work: Option<usize>,
    /// The lane around it, when it is not in a work yet.
    pub(super) lane: Option<(usize, usize)>,
    /// The stage that it is about, or the one of the reader, when there is one.
    pub(super) stage: Option<usize>,
}

/// The run as conditions and texts see it.
pub(super) struct View<'a> {
    pub(super) plan: &'a Plan<'a>,
    pub(super) inputs: &'a BTreeMap<String, Value>,
    pub(super) record: &'a Record,
}

impl Seen {
    /// Every value that is there.
    pub(crate) fn each(&self) -> impl Iterator<Item = &Given> {
        let all = match self {
            Self::One(one) => std::slice::from_ref(one),
            Self::Many(many) => many.as_slice(),
        };
        all.iter().flatten()
    }

    /// All of it as one value. Lists are joined into one, and what gave nothing is left out.
    pub(crate) fn joined(self) -> Option<Given> {
        let many = match self {
            Self::One(one) => return one,
            Self::Many(many) => many,
        };
        let from_step = many.iter().flatten().any(|given| given.from_step);
        let mut texts = Vec::new();
        let mut records = Vec::new();
        for given in many.into_iter().flatten() {
            match given.value {
                Value::ListOf(entries) => records.extend(entries),
                other => texts.extend(other.entries()),
            }
        }
        let value = if records.is_empty() {
            Value::List(texts)
        } else {
            Value::ListOf(records)
        };
        Some(Given { value, from_step })
    }
}

impl Run {
    /// What each piece of the text of `work` stands for. A piece that is text already is
    /// `None`.
    pub(crate) fn pieces(&self, work: usize) -> Vec<(Piece, Option<Seen>)> {
        let plan = Plan::new(&self.workflow);
        let stage = self.record.works[work].stage;
        let step = self.record.stages[stage].step;
        let view = View {
            plan: &plan,
            inputs: &self.inputs,
            record: &self.record,
        };
        let place = Place {
            from: From::Step(step),
            work: Some(work),
            lane: None,
            stage: None,
        };
        let Some((Ok(template), _)) = plan.nodes[step].step.template() else {
            return Vec::new();
        };
        let seen = |piece: Piece| {
            let seen = match &piece {
                Piece::Text(_) => None,
                Piece::Name(name) => Some(Seen::One(view.name(name, place))),
                Piece::Result { reference, all } => Some(view.result(reference, place, *all)),
            };
            (piece, seen)
        };
        template.pieces.into_iter().map(seen).collect()
    }
}

impl View<'_> {
    /// The lanes around `place`, from the inside out.
    fn lanes(&self, place: Place) -> Vec<(usize, usize)> {
        let mut lanes: Vec<_> = place.lane.into_iter().collect();
        let mut work = place.work;
        while let Some(at) = work {
            let inner = &self.record.works[at];
            lanes.push((inner.stage, inner.lane));
            work = self.record.stages[inner.stage].inside;
        }
        lanes
    }

    /// The stages around `place` that are in its file, from the inside out, each with the lane
    /// that it is in. Then the work of the step that runs that file, unless the run does.
    fn here(&self, place: Place) -> (Vec<(usize, Option<usize>)>, Option<usize>) {
        let within = self.plan.nodes[place.from.at()].within;
        let mut here = Vec::new();
        match (place.lane, place.stage) {
            (Some((stage, lane)), _) => here.push((stage, Some(lane))),
            (None, Some(stage)) => here.push((stage, None)),
            (None, None) => {}
        }
        let mut work = place.work;
        while let Some(at) = work {
            let Work { stage, lane, .. } = self.record.works[at];
            let step = self.record.stages[stage].step;
            if within == Some(step) {
                break;
            }
            here.push((stage, Some(lane)));
            work = self.record.stages[stage].inside;
        }
        (here, work)
    }

    /// The input or entry `name`, or what a script gave under that name.
    pub(super) fn name(&self, name: &str, place: Place) -> Option<Given> {
        let (here, flow) = self.here(place);
        let input = match flow {
            Some(work) => self.record.works[work].given.get(name).cloned(),
            None => self.inputs.get(name).map(|value| Given {
                value: value.clone(),
                from_step: self.record.outside.contains(name),
            }),
        };
        let given = |(stage, _): &(usize, _)| self.record.stages[*stage].given.get(name).cloned();
        input
            .or_else(|| here.iter().find_map(given))
            .or_else(|| self.entry(name, place))
    }

    fn entry(&self, name: &str, place: Place) -> Option<Given> {
        let (here, _) = self.here(place);
        let (stage, lane) = here.into_iter().find(|(stage, _)| {
            let step = self.plan.nodes[self.record.stages[*stage].step].step;
            step.each.as_ref().is_some_and(|each| each.entry == name)
        })?;
        self.record.stages[stage].lanes[lane?].entry.clone()
    }

    /// What the step at `at` gives the workflow that it runs, which is nothing for any other
    /// step.
    pub(super) fn handed(
        &self,
        at: usize,
        place: Place,
    ) -> Result<BTreeMap<String, Given>, String> {
        let (Kind::Uses { with, .. }, Some(flow)) =
            (&self.plan.nodes[at].step.kind, self.plan.flow(at))
        else {
            return Ok(BTreeMap::new());
        };
        let counted = counted(&flow.workflow);
        let mut handed = BTreeMap::new();
        for (name, with) in with {
            let inputs = &flow.workflow.inputs;
            let Some(input) = inputs.iter().find(|input| input.field.name == *name) else {
                continue;
            };
            let ty = &input.field.ty;
            let misfit = |why: String| format!("the input `{name}` {why}");
            let given = match with {
                With::Written(text) => ty.written(text).map(|value| Given {
                    value,
                    from_step: false,
                }),
                With::Name(from) => match self.name(from, place) {
                    Some(given) => typed(ty, given),
                    None => continue,
                },
                With::Result(from, all) => match self.result(from, place, *all).joined() {
                    Some(given) => typed(ty, given),
                    None => continue,
                },
            };
            let given = given.map_err(misfit)?;
            if counted.contains(name.as_str()) && whole(&given.value).is_none() {
                return Err(misfit("has to be a whole number from 1".to_owned()));
            }
            handed.insert(name.clone(), given);
        }
        let values = handed.iter();
        let values = values.map(|(name, given)| (name.clone(), given.value.clone()));
        let all = with_defaults(&flow.workflow.inputs, values.collect()).map_err(|missing| {
            let missing: Vec<_> = missing.into_iter().map(|(_, text)| text).collect();
            missing.join("; ")
        })?;
        for (name, value) in all {
            handed.entry(name).or_insert(Given {
                value,
                from_step: false,
            });
        }
        Ok(handed)
    }

    /// Everything that `stage` gave, by name.
    pub(super) fn gave(&self, stage: usize) -> BTreeMap<String, Value> {
        let step = self.record.stages[stage].step;
        let mut names = BTreeSet::new();
        self.plan.results(step, &mut names);
        let around = self.plan.nodes[step].above.unwrap_or(step);
        let gave = names.into_iter().filter_map(|name| {
            let (to, _) = self.plan.gives(step, &name)?;
            let path = self.plan.around(to).take_while(|at| *at != step);
            let mut path: Vec<usize> = path.collect();
            path.reverse();
            let look = Look {
                result: &name,
                is_branch: name == "branch" && self.plan.nodes[to].step.worktree,
                all: false,
                partial: false,
                inner: Vec::new(),
            };
            let found = self.stage(stage, &path, &look)?;
            let seen = if self.plan.is_many(to, From::Step(around)) {
                Seen::Many(found)
            } else {
                Seen::One(found.into_iter().next().flatten())
            };
            Some((name, seen.joined()?.value))
        });
        gave.collect()
    }

    /// What `reference` stands for. `all` is every round so far.
    pub(super) fn result(&self, reference: &Reference, place: Place, all: bool) -> Seen {
        let Reference { step, result } = reference;
        if let Some(entry) = self.entry(step, place) {
            let Value::ListOf(entries) = entry.value else {
                return Seen::One(None);
            };
            let mut fields = entries.into_iter().flatten();
            let field = fields.find(|(name, _)| name == result);
            return Seen::One(field.map(|(_, value)| Given {
                value,
                from_step: entry.from_step,
            }));
        }
        let Ok(named) = self.plan.named(step, place.from.at()) else {
            return Seen::One(None);
        };
        let own = matches!(result.as_str(), "failed" | "kept");
        let to = if own {
            Some(named)
        } else {
            self.plan.gives(named, result).map(|(to, _)| to)
        };
        let Some(to) = to else {
            return Seen::One(None);
        };
        let look = Look {
            result,
            is_branch: result == "branch" && self.plan.nodes[to].step.worktree,
            all,
            partial: matches!(place.from, From::Inside(_, true)),
            inner: self.lanes(place),
        };
        let found = self.find(to, place, &look).unwrap_or_default();
        if all || (result != "kept" && self.plan.is_many(to, place.from)) {
            Seen::Many(found)
        } else {
            Seen::One(found.into_iter().next().flatten())
        }
    }

    /// The results of the step at `to`, or `None` while there are none yet.
    fn find(&self, to: usize, place: Place, look: &Look<'_>) -> Option<Vec<Option<Given>>> {
        let mut path: Vec<usize> = self.plan.around(to).collect();
        path.reverse();
        let within = self.plan.nodes[place.from.at()].within;
        let all = || match self.here(place).1 {
            // Another time that the same workflow ran has nothing to do with this one.
            Some(flow) => {
                let on = path.iter().position(|at| Some(*at) == within)?;
                self.work(flow, &path[on + 1..], look)
            }
            None => self.below(&self.record.tops, &path, look),
        };
        if look.all {
            return all();
        }
        // From the inside out: this round, and then the rounds before it.
        if let Some((stage, _)) = place.lane
            && let Some(at) = self.on(&path, stage)
        {
            return self.stage(stage, &path[at + 1..], look);
        }
        let mut work = place.work;
        while let Some(at) = work {
            let current = &self.record.works[at];
            if within == Some(self.record.stages[current.stage].step) {
                break;
            }
            let lane = &self.record.stages[current.stage].lanes[current.lane];
            if let Some(on) = self.on(&path, current.stage) {
                let rounds = lane.tries.last()?;
                let until = rounds.iter().position(|round| *round == at)?;
                let mut rounds = rounds[..=until].iter().rev();
                let found = rounds.find_map(|round| self.work(*round, &path[on + 1..], look));
                if found.is_some() {
                    return found;
                }
            }
            work = self.record.stages[current.stage].inside;
        }
        all()
    }

    /// Where on the way to a step the step of `stage` is.
    fn on(&self, path: &[usize], stage: usize) -> Option<usize> {
        let step = self.record.stages[stage].step;
        path.iter().position(|at| *at == step)
    }

    fn below(
        &self,
        stages: &[usize],
        path: &[usize],
        look: &Look<'_>,
    ) -> Option<Vec<Option<Given>>> {
        let (first, rest) = path.split_first()?;
        let mut stages = stages.iter();
        let stage = stages.find(|stage| self.record.stages[**stage].step == *first)?;
        self.stage(*stage, rest, look)
    }

    /// What a stage gave, or a step below it at the end of `path`.
    fn stage(&self, at: usize, path: &[usize], look: &Look<'_>) -> Option<Vec<Option<Given>>> {
        let stage = &self.record.stages[at];
        match stage.state {
            Progress::Waiting | Progress::LeftOut => return None,
            Progress::Skipped => return Some(vec![None]),
            _ => {}
        }
        if path.is_empty() && look.result == "kept" {
            return Some(vec![Some(kept(stage))]);
        }
        // A reader inside this step sees only what belongs to its own entry.
        let step = self.plan.nodes[stage.step].step;
        let own = look
            .inner
            .iter()
            .find(|(inner, _)| self.record.stages[*inner].step == stage.step && at_once_many(step));
        let own = own.map(|(inner, lane)| {
            let entry = &self.record.stages[*inner].lanes[*lane].entry;
            let same = stage.lanes.iter().position(|lane| lane.entry == *entry);
            if entry.is_some() { same } else { Some(*lane) }
        });
        let working = stage.state == Progress::Running;
        if working && own.is_none() && !look.partial && !look.all {
            return None;
        }
        let mut found = Vec::new();
        let mut any = false;
        for (number, lane) in stage.lanes.iter().enumerate() {
            let outside = match own {
                Some(own) if own != Some(number) => continue,
                Some(_) => false,
                None => true,
            };
            if matches!(lane.state, Progress::Waiting | Progress::LeftOut)
                || (outside && lane.kept == Some(false) && look.result != "failed")
            {
                continue;
            }
            match self.lane(lane, path, look) {
                Some(gave) => {
                    any = true;
                    found.extend(gave);
                }
                // It was started and gave nothing so far.
                None if outside => found.push(None),
                None => {}
            }
        }
        (any || !found.is_empty() || !working).then_some(found)
    }

    fn lane(
        &self,
        lane: &super::Lane,
        path: &[usize],
        look: &Look<'_>,
    ) -> Option<Vec<Option<Given>>> {
        if path.is_empty() && look.result == "failed" {
            return match lane.state {
                Progress::Finished => Some(vec![Some(yes_no(false))]),
                Progress::Failed => Some(vec![Some(yes_no(true))]),
                Progress::Skipped => Some(vec![None]),
                _ => None,
            };
        }
        if path.is_empty() && look.is_branch {
            let given = |branch: &str| Given {
                value: Value::Text(branch.to_owned()),
                // Servo chose it.
                from_step: false,
            };
            return match lane.state {
                Progress::Waiting | Progress::Running | Progress::Interrupted => None,
                _ => Some(vec![lane.branch().map(given)]),
            };
        }
        let failed = lane.state == Progress::Failed && !lane.ran_out;
        if failed || lane.state == Progress::Skipped {
            return Some(vec![None]);
        }
        let rounds = lane.tries.last()?;
        if look.all {
            let gave = rounds
                .iter()
                .filter_map(|round| self.work(*round, path, look));
            return Some(gave.flatten().collect());
        }
        let mut latest = rounds.iter().rev();
        latest.find_map(|round| self.work(*round, path, look))
    }

    fn work(&self, at: usize, path: &[usize], look: &Look<'_>) -> Option<Vec<Option<Given>>> {
        let work = &self.record.works[at];
        if !path.is_empty() {
            return self.below(&work.stages, path, look);
        }
        (work.state == Progress::Finished).then(|| {
            let value = work.results.get(look.result).cloned();
            let step = self.plan.nodes[self.record.stages[work.stage].step].step;
            vec![value.map(|value| Given {
                value,
                // An answer is the owner's own words.
                from_step: !matches!(step.kind, Kind::Ask { .. }),
            })]
        })
    }

    /// The entries that `each` goes through, seen from before its step.
    pub(super) fn entries(&self, each: &Each, place: Place) -> Vec<Given> {
        let given = match &each.from {
            Entries::Written(entries) => Some(Given {
                value: Value::List(entries.clone()),
                from_step: false,
            }),
            Entries::Input(name) => self.name(name, place),
            Entries::Result(from) => self.result(from, place, false).joined(),
        };
        let Some(Given { value, from_step }) = given else {
            return Vec::new();
        };
        let values: Vec<Value> = match value {
            Value::ListOf(entries) => {
                let entries = entries.into_iter();
                entries.map(|entry| Value::ListOf(vec![entry])).collect()
            }
            other => other.entries().into_iter().map(Value::Text).collect(),
        };
        let given = |value| Given { value, from_step };
        values.into_iter().map(given).collect()
    }

    /// Whether `condition` holds.
    pub(super) fn holds(&self, condition: &Condition, place: Place) -> bool {
        let mut terms = condition.terms.iter();
        if condition.all {
            terms.all(|term| self.term(term, place))
        } else {
            terms.any(|term| self.term(term, place))
        }
    }

    fn term(&self, term: &Term, place: Place) -> bool {
        let seen = match &term.left {
            Operand::Name(name) => Seen::One(self.name(name, place)),
            Operand::Result(reference) => self.result(reference, place, false),
            Operand::Written(_) => return false,
        };
        let right = match &term.right {
            Operand::Written(text) => Some(text.clone()),
            Operand::Name(name) => self.name(name, place).map(|given| given.value.text()),
            Operand::Result(_) => None,
        };
        let Some(right) = right else {
            return false;
        };
        let matches = |given: &Option<Given>| {
            let given = given.as_ref();
            given.is_some_and(|given| compare(&given.value, term.sign, &right))
        };
        match (seen, term.many) {
            (Seen::One(one), None) => matches(&one),
            (Seen::Many(many), Some(count)) => {
                let good = many.iter().filter(|given| matches(given)).count();
                match count {
                    Many::Any => good > 0,
                    Many::All => good == many.len() && good > 0,
                    Many::None => good == 0 && many.iter().all(Option::is_some),
                    Many::Most => good * 2 > many.len(),
                    Many::AtLeast(least) => good >= least as usize,
                }
            }
            _ => false,
        }
    }

    /// The number that `count` stands for at a step in the group `inside`.
    pub(super) fn count(&self, count: &Count, inside: Option<usize>) -> usize {
        let name = match count {
            Count::Fixed(count) => return *count as usize,
            Count::Input(name) => name,
        };
        let around = |work: &usize| self.record.stages[self.record.works[*work].stage].inside;
        let mut around = std::iter::successors(inside, around);
        let flow = around.find(|work| {
            let step = self.record.stages[self.record.works[*work].stage].step;
            self.plan.flow(step).is_some()
        });
        let input = match flow {
            Some(work) => {
                let given = self.record.works[work].given.get(name);
                given.map(|given| &given.value)
            }
            None => self.inputs.get(name),
        };
        input.and_then(whole).unwrap_or(1)
    }
}

/// `given` as a value of the type `ty`.
fn typed(ty: &Type, given: Given) -> Result<Given, String> {
    let is_same = match (ty, &given.value) {
        (Type::File, Value::File(_) | Value::Image(_)) | (Type::Image, Value::Image(_)) => true,
        // A path that a step wrote as text was never looked at.
        (Type::File | Type::Image, _) => return Err(format!("has to be {}", ty.wanted())),
        _ => false,
    };
    if is_same {
        return Ok(given);
    }
    let value = ty.value(&given.value.entries())?;
    Ok(Given { value, ..given })
}

/// The value of `input` as a count, when it is a whole number from 1.
pub(crate) fn whole(value: &Value) -> Option<usize> {
    match value {
        Value::Number(number) if number.fract() == 0.0 && (1.0..=1e6).contains(number) => {
            number.to_string().parse().ok()
        }
        _ => None,
    }
}

/// What is looked for, and by whom.
struct Look<'a> {
    result: &'a str,
    /// Whether that is the branch of a worktree, which the lane has and not its work.
    is_branch: bool,
    all: bool,
    /// Whether entries that still work count too, as ones that gave nothing so far.
    partial: bool,
    /// The lanes that the reader is in.
    inner: Vec<(usize, usize)>,
}

fn kept(stage: &super::Stage) -> Given {
    let lanes = stage.lanes.iter().filter(|lane| lane.kept == Some(true));
    let entries: Vec<_> = lanes.map(|lane| lane.entry.clone()).collect();
    let empty = Given {
        value: Value::List(Vec::new()),
        from_step: false,
    };
    // An entry is a text or one record, and joining makes them the list they came from.
    match Seen::Many(entries).joined() {
        Some(given) => given,
        None => empty,
    }
}

fn yes_no(yes: bool) -> Given {
    Given {
        value: Value::YesNo(yes),
        from_step: false,
    }
}

fn compare(left: &Value, sign: Sign, right: &str) -> bool {
    let right = right.trim();
    if let Value::Number(left) = left {
        let Ok(right) = right.parse::<f64>() else {
            return false;
        };
        return match sign {
            Sign::Is => *left == right,
            Sign::IsNot => *left != right,
            Sign::Below => *left < right,
            Sign::AtMost => *left <= right,
            Sign::Above => *left > right,
            Sign::AtLeast => *left >= right,
        };
    }
    let same = left.text().trim().to_lowercase() == right.to_lowercase();
    match sign {
        Sign::Is => same,
        Sign::IsNot => !same,
        _ => false,
    }
}

/// Whether the entries of `step` are asked about one by one, because its `if` names them.
pub(super) fn by_entry(step: &Step) -> bool {
    let (Some(each), Some(when)) = (&step.each, &step.when) else {
        return false;
    };
    let named = |operand: &Operand| match operand {
        Operand::Name(name) => *name == each.entry,
        Operand::Result(reference) => reference.step == each.entry,
        Operand::Written(_) => false,
    };
    let mut terms = when.terms.iter();
    terms.any(|term| named(&term.left) || named(&term.right))
}

/// What a run is given for each input of its workflow, with the defaults.
///
/// # Errors
///
/// Every input that is missing, by its name, with a line that says so.
pub(crate) fn with_defaults(
    inputs: &[Input],
    mut given: BTreeMap<String, Value>,
) -> Result<BTreeMap<String, Value>, Vec<(String, String)>> {
    let mut missing = Vec::new();
    for input in inputs {
        let name = &input.field.name;
        if given.contains_key(name) {
            continue;
        }
        match &input.default {
            Some(default) => {
                given.insert(name.clone(), default.clone());
            }
            None if input.optional => {}
            None => {
                let text = format!("the input `{name}` is missing: {}", input.about);
                missing.push((name.clone(), text));
            }
        }
    }
    if missing.is_empty() {
        Ok(given)
    } else {
        Err(missing)
    }
}
