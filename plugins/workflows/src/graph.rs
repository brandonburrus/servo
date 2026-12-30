//! A run as one graph, for programs that read it.

use std::collections::BTreeMap;

use serde_json::{Map, Value as Json, json};

use crate::condition::Reference;
use crate::file::{Entries, Kind, With};
use crate::live::{Moment, standing};
use crate::run::Run;
use crate::show;
use crate::template::Piece;
use crate::value::Value;

const VERSION: u32 = 1;

/// The run as `workflow show --json` prints it.
pub(crate) fn json(moment: &Moment) -> Json {
    let run = &moment.run;
    let mut steps = Vec::new();
    for (at, stage) in run.record.stages.iter().enumerate() {
        let works = stage
            .lanes
            .iter()
            .flat_map(|lane| lane.tries.iter().flatten());
        let works: Vec<usize> = works.copied().collect();
        let step = run.heading(stage.step);
        let kind = match step.kind {
            Kind::Agent { .. } => "agent",
            Kind::Ask { .. } => "ask",
            Kind::Command { .. } => "command",
            Kind::Group { .. } => "group",
            Kind::Uses { .. } => "workflow",
        };
        let inside = stage.inside.map(|work| run.name(work));
        if works.is_empty() {
            steps.push(json!({
                "id": step.name,
                "kind": kind,
                "in": inside,
                "state": show::state(stage.state).replace(' ', "_"),
                "after": after(run, at, None),
            }));
            continue;
        }
        for work in works {
            let record = &run.record.works[work];
            let told = moment.stored.steps.get(&work);
            let given = stage.given.iter().chain(&record.given);
            let given = given.map(|(name, given)| (name.clone(), given.value.json()));
            let given: Map<String, Json> = given.collect();
            let mut entry = json!({
                "id": run.name(work),
                "kind": kind,
                "in": inside,
                "state": show::state(record.state).replace(' ', "_"),
                "after": after(run, at, Some(work)),
                "outputs": values(&record.results),
            });
            if !given.is_empty() {
                entry["inputs"] = given.into();
            }
            if let Some(input) = run.entry(work) {
                entry["entry"] = input.json();
            }
            if let Some(agent) = told.and_then(|told| told.agent.as_ref()) {
                entry["agent"] = agent.clone().into();
            }
            let why = run.why(work);
            if !why.is_empty() {
                entry["reason"] = why.into();
            }
            steps.push(entry);
        }
    }
    // Exact enough for a sum that a person reads.
    #[allow(clippy::cast_precision_loss)]
    let cost = moment.stored.cost_micros.map(|cost| cost as f64 / 1e6);
    json!({
        "version": VERSION,
        "run": moment.stored.number,
        "workflow": run.workflow().name,
        "state": standing(run.state()),
        "reason": run.reason(),
        "inputs": values(run.inputs()),
        "cost_usd": cost,
        "steps": steps,
    })
}

fn values(values: &BTreeMap<String, Value>) -> Json {
    let values = values
        .iter()
        .map(|(name, value)| (name.clone(), value.json()));
    Json::Object(values.collect::<Map<_, _>>())
}

/// What a step waited for: the one before it in its group, and those whose results its text
/// and its entries name.
fn after(run: &Run, stage: usize, work: Option<usize>) -> Vec<String> {
    let stages = &run.record.stages;
    let inside = stages[stage].inside;
    let step = run.heading(stages[stage].step);
    let beside: &[usize] = match inside {
        Some(work) => &run.record.works[work].stages,
        None => &run.record.tops,
    };
    let is_parallel =
        inside.is_some_and(|work| run.is_together(work) || run.record.works[work].grows.is_some());
    // The names in a file are those of its own steps.
    let above = &step.name[..step.name.len() - step.heading().len()];
    let named = |reference: &Reference| format!("{above}{}", reference.step);
    let mut names = Vec::new();
    let place = beside
        .iter()
        .position(|it| *it == stage)
        .unwrap_or_default();
    if !is_parallel && let Some(before) = place.checked_sub(1) {
        names.push(run.heading(stages[beside[before]].step).name.clone());
    }
    if let Some(each) = &step.each
        && let Entries::Result(from) = &each.from
    {
        names.push(named(from));
    }
    if let Kind::Uses { with, .. } = &step.kind {
        names.extend(with.iter().filter_map(|(_, with)| match with {
            With::Result(reference, _) => Some(named(reference)),
            _ => None,
        }));
    }
    if let Some((Ok(template), _)) = step.template() {
        names.extend(template.pieces.iter().filter_map(|piece| match piece {
            Piece::Result { reference, .. } => Some(named(reference)),
            _ => None,
        }));
    }
    let mut found = Vec::new();
    // A round, and another try, come after the last one.
    let earlier = stages[stage].lanes.iter().find_map(|lane| {
        let works: Vec<usize> = lane.tries.iter().flatten().copied().collect();
        let at = works.iter().position(|it| Some(*it) == work)?;
        at.checked_sub(1).map(|at| works[at])
    });
    found.extend(earlier.map(|work| run.name(work)));
    for name in names {
        // An entry has the name of no step.
        let ids = match nearest(run, inside, stage, &name) {
            Some(stage) => lasts(run, stage),
            None if run.workflow_has(&name) => vec![name],
            None => Vec::new(),
        };
        for id in ids {
            if !found.contains(&id) {
                found.push(id);
            }
        }
    }
    found
}

/// The stage of the heading `name` that a step in the group `inside` means: one beside it or
/// in a group beside it, or else beside the group that it is in.
fn nearest(run: &Run, inside: Option<usize>, from: usize, name: &str) -> Option<usize> {
    let stages = &run.record.stages;
    let (mut inside, mut from) = (inside, from);
    loop {
        let beside = match inside {
            Some(work) => &run.record.works[work].stages,
            None => &run.record.tops,
        };
        let before = beside.iter().take_while(|it| **it != from);
        let mut open: Vec<usize> = before.copied().collect();
        while let Some(at) = open.pop() {
            if run.heading(stages[at].step).name == name {
                return Some(at);
            }
            let works = stages[at]
                .lanes
                .iter()
                .flat_map(|lane| lane.tries.iter().flatten());
            open.extend(works.flat_map(|work| &run.record.works[*work].stages));
        }
        let at = inside?;
        from = run.record.works[at].stage;
        inside = stages[from].inside;
    }
}

/// The newest start of each entry of a stage, or its heading when it has not started.
fn lasts(run: &Run, stage: usize) -> Vec<String> {
    let stage = &run.record.stages[stage];
    let lanes = stage.lanes.iter();
    let last = lanes.filter_map(|lane| lane.tries.iter().flatten().last());
    let last: Vec<String> = last.map(|work| run.name(*work)).collect();
    match last.is_empty() {
        true => vec![run.heading(stage.step).name.clone()],
        false => last,
    }
}
