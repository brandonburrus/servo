//! A run as text: its steps, one step in full, and the few lines that go with a message.

use std::collections::BTreeMap;
use std::time::Duration;

use servo_agent_plugin_sdk::protocol::{WorkflowAt, time_taken, workflow_step};

use servo_agent_plugin_sdk::{format_count, format_usd};

use crate::file::{Limits, Workflow};
use crate::live::{Moment, standing};
use crate::run::{Progress, Run};
use crate::store::{Stored, now_ms};
use crate::value::Value;

/// More entries than this are folded into one row for each state.
const ENTRIES_MAX: usize = 20;

/// The most steps with one state that the state beside a message names.
const NAMED_MAX: usize = 8;

/// The most steps at the top that it has.
const TOPS_MAX: usize = 20;

/// The most characters of an input beside the name of a step.
const INPUT_MAX: usize = 40;

/// The most characters of the results in a table.
const RESULTS_MAX: usize = 60;

/// One row of a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    /// How deep in groups it is.
    pub(crate) depth: usize,
    /// What the step is called, with its number.
    pub(crate) name: String,
    /// The entry it works on.
    pub(crate) input: Option<String>,
    pub(crate) state: Progress,
    /// The work it is about. A step that has not started has none.
    pub(crate) work: Option<usize>,
    /// How many entries it stands for, when it stands for several.
    pub(crate) many: Option<usize>,
}

impl Row {
    /// The step and its input: `Test: src/parser.js`.
    pub(crate) fn title(&self) -> String {
        match &self.input {
            Some(input) => format!("{}: {input}", workflow_step(&self.name).0),
            None => shown(&self.name),
        }
    }
}

/// What a person reads for a step that is called `step`: `Test #2` for `Test#2`.
pub(crate) fn shown(step: &str) -> String {
    match workflow_step(step) {
        (name, Some(number)) => format!("{name} #{number}"),
        (name, None) => name.to_owned(),
    }
}

pub(crate) fn lasted_ms(ms: u64) -> String {
    time_taken(Duration::from_millis(ms))
}

pub(crate) fn state(progress: Progress) -> &'static str {
    match progress {
        Progress::Waiting => "waiting",
        Progress::Running => "running",
        Progress::Interrupted => "interrupted",
        Progress::Finished => "finished",
        Progress::Failed => "failed",
        Progress::Skipped => "skipped",
        Progress::LeftOut => "left out",
    }
}

/// The first line of `text`, cut to `most` characters.
pub(crate) fn brief(text: &str, most: usize) -> String {
    let line = text.trim().lines().next().unwrap_or_default();
    let is_whole = line.chars().count() <= most && line.len() == text.trim().len();
    if is_whole {
        return line.to_owned();
    }
    let kept: String = line.chars().take(most.saturating_sub(3)).collect();
    format!("{}...", kept.trim_end())
}

/// The first `most` lines of `text`, each cut to a length that fits.
pub(crate) fn brief_lines(text: &str, most: usize) -> String {
    let mut lines: Vec<String> = text
        .lines()
        .take(most)
        .map(|line| brief(line, 200))
        .collect();
    if text.lines().nth(most).is_some() {
        lines.push("...".to_owned());
    }
    lines.join("\n")
}

/// The entry that a step works on, in a few words.
pub(crate) fn input(run: &Run, work: usize) -> Option<String> {
    let named = entry(run.entry(work)?);
    (!named.is_empty()).then_some(named)
}

/// An entry in a few words: its first field, when it has several.
pub(crate) fn entry(entry: &Value) -> String {
    let text = match entry {
        Value::ListOf(entries) => {
            let first = entries.first().and_then(|fields| fields.first());
            first.map(|(_, value)| value.text()).unwrap_or_default()
        }
        other => other.text(),
    };
    brief(&text, INPUT_MAX)
}

/// A step and its input: `Test: src/parser.js`.
pub(crate) fn titled(run: &Run, work: usize) -> String {
    let name = &run.step(work).name;
    match input(run, work) {
        Some(input) => format!("{name}: {input}"),
        None => shown(&run.name(work)),
    }
}

/// A step by its number, with its input: `Test#2 (src/parser.js)`.
pub(crate) fn titled_in_full(run: &Run, work: usize) -> String {
    match input(run, work) {
        Some(input) => format!("{} ({input})", run.name(work)),
        None => run.name(work),
    }
}

/// The inputs of a workflow, those that can be left out in brackets.
pub(crate) fn inputs(workflow: &Workflow) -> String {
    let inputs = workflow.inputs.iter().map(|input| match input.optional {
        true => format!("[{}]", input.field.name),
        false => input.field.name.clone(),
    });
    inputs.collect::<Vec<_>>().join(", ")
}

/// Every step of a run, those in a group below it.
pub(crate) fn rows(run: &Run) -> Vec<Row> {
    let mut rows = Vec::new();
    for stage in &run.record.tops {
        stage_rows(run, *stage, 0, &mut rows);
    }
    rows
}

/// The steps in a group.
pub(crate) fn rows_in(run: &Run, group: usize) -> Vec<Row> {
    let mut rows = Vec::new();
    for stage in &run.record.works[group].stages {
        stage_rows(run, *stage, 0, &mut rows);
    }
    rows.retain(|row| row.depth == 0);
    rows
}

fn stage_rows(run: &Run, at: usize, depth: usize, rows: &mut Vec<Row>) {
    let stage = &run.record.stages[at];
    let lanes = &stage.lanes;
    let started = lanes
        .iter()
        .any(|lane| lane.tries.iter().any(|it| !it.is_empty()));
    let step = run.heading(stage.step);
    if !started {
        let lane = lanes.iter().map(|lane| lane.state).next_back();
        rows.push(Row {
            depth,
            name: step.name.clone(),
            input: None,
            state: match stage.state {
                Progress::Running => lane.unwrap_or(Progress::Waiting),
                state => state,
            },
            work: None,
            many: None,
        });
        return;
    }
    let folds = lanes.len() > ENTRIES_MAX;
    let mut folded: BTreeMap<&'static str, (Progress, usize)> = BTreeMap::new();
    for lane in lanes {
        let is_near = matches!(
            lane.state,
            Progress::Running | Progress::Interrupted | Progress::Failed
        );
        let works = lane.tries.iter().flatten();
        if (folds && !is_near) || works.clone().next().is_none() {
            let count = folded.entry(state(lane.state)).or_insert((lane.state, 0));
            count.1 += 1;
            continue;
        }
        for work in works {
            let record = &run.record.works[*work];
            rows.push(Row {
                depth,
                name: run.name(*work),
                input: input(run, *work),
                state: match run.has_run_out(*work) {
                    true => lane.state,
                    false => record.state,
                },
                work: Some(*work),
                many: None,
            });
            for inner in &record.stages {
                stage_rows(run, *inner, depth + 1, rows);
            }
        }
    }
    for (state, many) in folded.into_values() {
        rows.push(Row {
            depth,
            name: step.name.clone(),
            input: None,
            state,
            work: None,
            many: Some(many),
        });
    }
}

/// How many agents and commands have each state, in words: `3 finished, 1 running`.
pub(crate) fn progress(run: &Run) -> String {
    let leaves = run.record.works.iter().filter(|work| work.is_leaf());
    let count = |state: Progress| leaves.clone().filter(|work| work.state == state).count();
    let parts = [
        Progress::Finished,
        Progress::Running,
        Progress::Interrupted,
        Progress::Failed,
    ];
    let parts = parts.map(|progress| {
        let many = count(progress);
        (many > 0).then(|| format!("{many} {}", state(progress)))
    });
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    if parts.is_empty() && run.is_preparing() {
        "its setup runs".to_owned()
    } else if parts.is_empty() {
        "no steps yet".to_owned()
    } else {
        parts.join(", ")
    }
}

/// Every agent and command that failed.
pub(crate) fn failed(run: &Run) -> Vec<String> {
    let works = run.record.works.iter().enumerate();
    works
        .filter(|(_, work)| work.state == Progress::Failed && work.is_leaf())
        .map(|(at, _)| run.name(at))
        .collect()
}

/// What the last step at the top gave that gave anything.
pub(crate) fn result(run: &Run) -> Option<String> {
    let mut tops = run.record.tops.iter().rev();
    let found = tops.find_map(|stage| {
        let mut found = Vec::new();
        given(run, *stage, &mut found);
        (!found.is_empty()).then_some(found)
    })?;
    let is_one = found.len() == 1;
    let texts = found.into_iter().map(|(work, text)| match is_one {
        true => text,
        false => format!("{}\n{text}", titled(run, work)),
    });
    Some(texts.collect::<Vec<_>>().join("\n\n"))
}

fn given(run: &Run, stage: usize, found: &mut Vec<(usize, String)>) {
    for lane in &run.record.stages[stage].lanes {
        if lane.kept == Some(false) {
            continue;
        }
        let Some(work) = lane.tries.last().and_then(|rounds| rounds.last()) else {
            continue;
        };
        let record = &run.record.works[*work];
        let gives = record.is_leaf() || record.grows.is_some();
        if record.state == Progress::Finished && gives {
            let text = results(&record.results);
            if !text.is_empty() {
                found.push((*work, text));
                continue;
            }
        }
        for inner in &record.stages {
            given(run, *inner, found);
        }
    }
}

/// Results in full. One that a step has by itself needs no name.
pub(crate) fn results(results: &BTreeMap<String, Value>) -> String {
    // The lines are its output again.
    let shown = results.iter().filter(|(name, _)| *name != "lines");
    let texts = shown.filter_map(|(name, value)| {
        let text = value.text();
        match name.as_str() {
            "answer" | "output" => (!text.is_empty()).then_some(text),
            "passed" if *value == Value::YesNo(true) => None,
            _ if text.contains('\n') => Some(format!("{name}:\n{text}")),
            _ => Some(format!("{name}: {text}")),
        }
    });
    texts.collect::<Vec<_>>().join("\n")
}

/// Results in a few words, for a table.
pub(crate) fn results_brief(values: &BTreeMap<String, Value>) -> String {
    let shown = values
        .iter()
        .filter(|(name, _)| !matches!(name.as_str(), "lines" | "output" | "answer"));
    let texts = shown.map(|(name, value)| match value {
        Value::List(entries) => format!("{} {name}", entries.len()),
        Value::ListOf(entries) => format!("{} {name}", entries.len()),
        other => format!("{name} {}", brief(&other.text(), 20)),
    });
    brief(&texts.collect::<Vec<_>>().join(", "), RESULTS_MAX)
}

/// The time and the spending of a run.
pub(crate) fn spent(moment: &Moment) -> String {
    let stored = &moment.stored;
    let time = lasted_ms(stored.lasted_ms(now_ms()));
    match stored.cost_micros {
        // Exact enough for a sum that a person reads.
        #[allow(clippy::cast_precision_loss)]
        Some(cost) if cost > 0 => format!("{time}, {}", format_usd(cost as f64 / 1e6)),
        _ => time,
    }
}

/// How long a run took and what it cost, with the limits that it has.
pub(crate) fn spent_of(stored: &Stored, limits: &Limits) -> String {
    // Exact enough for sums that a person reads.
    #[allow(clippy::cast_precision_loss)]
    let money = |cost: u64| format_usd(cost as f64 / 1e6);
    let of = |used: String, most: Option<String>| match most {
        Some(most) => format!("{used} of {most}"),
        None => used,
    };
    let time = lasted_ms(stored.lasted_ms(now_ms()));
    let mut parts = vec![of(time, limits.time.map(time_taken))];
    if let Some(cost) = stored.cost_micros.filter(|cost| *cost > 0) {
        parts.push(of(money(cost), limits.spend.cost_micros.map(money)));
    }
    if let Some(most) = limits.spend.tokens {
        let (used, most) = (format_count(stored.tokens), format_count(most));
        parts.push(format!("{used} of {most} tokens"));
    }
    if let Some(most) = limits.spend.requests {
        parts.push(format!("{} of {most} requests", stored.requests));
    }
    parts.join(", ")
}

pub(crate) fn steps(count: u32) -> String {
    match count {
        1 => "step".to_owned(),
        count => format!("{count} steps"),
    }
}

/// The whole run as a table.
pub(crate) fn table(moment: &Moment) -> String {
    let run = &moment.run;
    let head = format!(
        "{}: {}, {}",
        run.workflow().name,
        standing(run.state()),
        spent(moment)
    );
    let mut lines = vec![match run.reason() {
        Some(reason) => format!("{head}\n{reason}"),
        None if run.is_preparing() => format!("{head}\nits setup runs"),
        None => head,
    }];
    let mut cells = vec![["STEP", "STATE", "AGENT", "TIME", "RESULTS"].map(str::to_owned)];
    for row in rows(run) {
        let told = row.work.and_then(|work| moment.stored.steps.get(&work));
        let agent = told.and_then(|told| told.agent.clone());
        let time = told.map(|told| {
            let end = told.ended_ms.unwrap_or_else(now_ms);
            lasted_ms(end.saturating_sub(told.started_ms))
        });
        let mut gave = row.work.map_or_else(String::new, |work| {
            let record = &run.record.works[work];
            match row.state {
                Progress::Failed => run.why(work),
                _ => results_brief(&record.results),
            }
        });
        if let Some(input) = &row.input {
            gave = match gave.is_empty() {
                true => format!("for {input}"),
                false => format!("for {input}: {gave}"),
            };
        }
        let name = match row.many {
            Some(many) => format!("{} ({many} more)", row.name),
            None => row.name,
        };
        cells.push([
            format!("{}{name}", "  ".repeat(row.depth)),
            state(row.state).to_owned(),
            agent.unwrap_or_default(),
            time.unwrap_or_default(),
            gave,
        ]);
    }
    lines.push(aligned(&cells));
    lines.join("\n")
}

/// Rows with their columns below each other. The last column is as wide as it is.
pub(crate) fn aligned<const N: usize>(cells: &[[String; N]]) -> String {
    let wide = |column: usize| {
        let cells = cells.iter().map(|row| row[column].chars().count());
        cells.max().unwrap_or_default()
    };
    let widths: Vec<usize> = (0..N).map(wide).collect();
    let rows = cells.iter().map(|row| {
        let cells = row.iter().zip(&widths);
        let cells = cells.map(|(cell, width)| format!("{cell:width$}"));
        cells.collect::<Vec<_>>().join("  ").trim_end().to_owned()
    });
    rows.collect::<Vec<_>>().join("\n")
}

/// One step in full.
pub(crate) fn step(moment: &Moment, work: usize) -> String {
    let run = &moment.run;
    let record = &run.record.works[work];
    let mut out = format!("{}: {}", run.name(work), state(record.state));
    let why = run.why(work);
    if !why.is_empty() {
        out.push_str(&format!(", because {why}"));
    }
    let mut part = |title: &str, text: &str| {
        if !text.trim().is_empty() {
            out.push_str(&format!("\n\n{title}\n{}", text.trim_end()));
        }
    };
    if let Some(entry) = run.entry(work) {
        part("ENTRY", &entry.text());
    }
    let given = run.record.stages[record.stage].given.iter();
    let given = given.chain(&record.given);
    let given = given.map(|(name, given)| format!("{name}: {}", given.value.text()));
    part("INPUTS", &given.collect::<Vec<_>>().join("\n"));
    let told = moment.stored.steps.get(&work);
    if let Some(told) = told {
        part("AGENT", told.agent.as_deref().unwrap_or_default());
        part("TASK", told.task.as_deref().unwrap_or_default());
        part("COMMAND", told.line.as_deref().unwrap_or_default());
    }
    let tree = run.tree_of(work);
    if let Some(tree) = tree.and_then(|tree| moment.stored.trees.get(&tree)) {
        part("WORKTREE", &tree.dir.display().to_string());
    }
    if tree.is_some() {
        part("BRANCH", run.branch(work).unwrap_or_default());
    }
    if !record.stages.is_empty() {
        let mut rows = Vec::new();
        for stage in &record.stages {
            stage_rows(run, *stage, 0, &mut rows);
        }
        let rows = rows.iter().map(|row| {
            let name = format!("{}{}", "  ".repeat(row.depth), row.name);
            format!("{name}: {}", state(row.state))
        });
        part("STEPS", &rows.collect::<Vec<_>>().join("\n"));
    }
    let results = results(&record.results);
    part("RESULTS", &results);
    if let Some(said) = told.and_then(|told| told.said.as_deref())
        && !results.contains(said.trim())
    {
        part("LAST WORDS", said);
    }
    if let Some(tail) = moment.tails.get(&work) {
        part("OUTPUT SO FAR", tail);
    }
    out
}

/// Where the run is: the step at work, or the group and how far it is where many run at once.
pub(crate) fn at(run: &Run) -> Option<WorkflowAt> {
    if run.is_preparing() {
        return Some(WorkflowAt::new("setup".to_owned(), false));
    }
    let mut tops = run.record.tops.iter();
    let going = tops.find(|at| run.record.stages[**at].state == Progress::Running)?;
    Some(WorkflowAt::new(
        place(run, *going),
        !run.repairs().is_empty() || !run.questions().is_empty(),
    ))
}

fn place(run: &Run, at: usize) -> String {
    let stages = &run.record.stages;
    let (stage, name) = (&stages[at], &run.heading(stages[at].step).name);
    let is_over = |state: Progress| {
        !matches!(
            state,
            Progress::Waiting | Progress::Running | Progress::Interrupted
        )
    };
    if stage.lanes.len() > 1 {
        // One that waits for a repair is not done with.
        let ended = stage.lanes.iter().filter(|lane| {
            is_over(lane.state) && (lane.state != Progress::Failed || lane.passed_over)
        });
        return format!("{name} {} of {}", ended.count(), stage.lanes.len());
    }
    let mut rounds = stage.lanes.iter().filter_map(|lane| lane.tries.last());
    let Some(work) = rounds.next().and_then(|rounds| rounds.last()) else {
        return name.clone();
    };
    let inside = &run.record.works[*work].stages;
    let mut going = inside
        .iter()
        .filter(|at| stages[**at].state == Progress::Running);
    match (going.next(), going.next()) {
        (None, _) => shown(&run.name(*work)),
        (Some(one), None) => place(run, *one),
        _ => {
            let ended = inside.iter().filter(|at| is_over(stages[**at].state));
            format!("{name} {} of {}", ended.count(), inside.len())
        }
    }
}

/// The state that goes to the session with a message of the owner. It has names of the file,
/// numbers, and states, and nothing that a step or an entry says.
pub(crate) fn beside_message(moment: &Moment) -> String {
    let run = &moment.run;
    let mut lines = vec![format!(
        "Workflow {}: {} for {}",
        run.workflow().name,
        standing(run.state()),
        spent(moment)
    )];
    let tops = &run.record.tops;
    let mut cells = Vec::new();
    for at in tops.iter().take(TOPS_MAX) {
        let stage = &run.record.stages[*at];
        let name = run.heading(stage.step).name.clone();
        cells.push([name, standing_of(run, *at)]);
    }
    lines.push(aligned(&cells));
    if tops.len() > TOPS_MAX {
        lines.push(format!("and {} more steps", tops.len() - TOPS_MAX));
    }
    let named = |works: Vec<usize>| {
        let names: Vec<_> = works
            .iter()
            .take(NAMED_MAX)
            .map(|at| run.name(*at))
            .collect();
        match works.len().saturating_sub(NAMED_MAX) {
            0 => names.join(", "),
            more => format!("{} and {more} more", names.join(", ")),
        }
    };
    let questions = run.questions();
    let mut working = run.working();
    working.retain(|work| !questions.contains(work));
    if !working.is_empty() {
        lines.push(format!("Running now: {}", named(working)));
    }
    if !questions.is_empty() {
        lines.push(format!("Waits for the user's answer: {}", named(questions)));
    }
    let repairs = run.repairs().into_iter();
    let repairs: Vec<usize> = repairs.filter_map(|lane| run.last(lane)).collect();
    let one = repairs.first().map(|work| run.name(*work));
    if !repairs.is_empty() {
        lines.push(format!("Failed, needs you or the user: {}", named(repairs)));
    }
    lines.push(match one {
        Some(one) => format!("For more: workflow show, or workflow show {}", quoted(&one)),
        None => "For more: workflow show".to_owned(),
    });
    lines.join("\n")
}

/// The name of a step as a word of a command line.
pub(crate) fn quoted(name: &str) -> String {
    match name.contains(' ') {
        true => format!("\"{name}\""),
        false => name.to_owned(),
    }
}

/// How a step at the top stands, with how many of its entries.
fn standing_of(run: &Run, at: usize) -> String {
    let stage = &run.record.stages[at];
    if stage.lanes.len() < 2 {
        let lane = stage.lanes.first().map(|lane| lane.state);
        return state(match (stage.state, lane) {
            (Progress::Running, Some(lane)) => lane,
            (state, _) => state,
        })
        .to_owned();
    }
    let states = [
        Progress::Finished,
        Progress::Running,
        Progress::Interrupted,
        Progress::Failed,
        Progress::Skipped,
        Progress::Waiting,
        Progress::LeftOut,
    ];
    let counts = states.map(|progress| {
        let lanes = stage.lanes.iter().filter(|lane| lane.state == progress);
        match lanes.count() {
            0 => None,
            many => Some(format!("{many} {}", state(progress))),
        }
    });
    let counts: Vec<String> = counts.into_iter().flatten().collect();
    format!("{} entries: {}", stage.lanes.len(), counts.join(", "))
}

#[cfg(test)]
mod tests;
