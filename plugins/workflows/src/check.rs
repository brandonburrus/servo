//! Whether the steps of a workflow can work together: that each name in a text and in a
//! condition stands for something, that it can exist by then, and that its type fits.

use crate::condition::Condition;
use crate::file::{Count, Entries, Flow, Kind, Problem, Repeat, With, Workflow};
use crate::flows::counted;
use crate::plan::{From, Plan, at_once_many, in_turn};
use crate::template::Piece;
use crate::value::Type;

/// Everything about `workflow` that cannot work, in the order of its file.
#[must_use]
pub fn check(workflow: &Workflow) -> Vec<Problem> {
    let mut check = Check {
        plan: Plan::new(workflow),
        problems: Vec::new(),
    };
    for at in 0..check.plan.nodes.len() {
        check.step(at);
    }
    check.problems.sort();
    check.problems.dedup();
    check.problems
}

/// The plan, and what was found to be wrong with it.
struct Check<'a> {
    plan: Plan<'a>,
    problems: Vec<Problem>,
}

impl Check<'_> {
    fn wrong(&mut self, at: usize, line: u32, text: impl Into<String>) {
        let node = &self.plan.nodes[at];
        let flow = node.within.and_then(|within| self.plan.flow(within));
        self.problems.push(Problem {
            line,
            step: Some(node.step.heading().to_owned()),
            text: text.into(),
            of: flow.map(|flow| flow.shown.clone()),
        });
    }

    fn step(&mut self, at: usize) {
        let step = self.plan.nodes[at].step;
        self.names(at);
        for count in step.counts() {
            self.count(at, count);
        }
        if let Some(each) = &step.each {
            match &each.from {
                Entries::Written(_) => {}
                Entries::Input(name) => match self.plan.given(name, at) {
                    Some(field) if field.ty.is_list() => {}
                    Some(_) => {
                        let text =
                            format!("`for each` needs a list, and the input `{name}` is none");
                        self.wrong(at, step.line, text);
                    }
                    None => {
                        let text = format!(
                            "`for each` needs a list: `{name}` is no input, and a list that is \
                             written out has a comma"
                        );
                        self.wrong(at, step.line, text);
                    }
                },
                Entries::Result(reference) if reference.step == each.entry => {
                    let text = format!("`{}` cannot come from itself", each.entry);
                    self.wrong(at, step.line, text);
                }
                Entries::Result(reference) => {
                    match self.plan.result(reference, From::Step(at), false) {
                        Ok(found) if found.many || found.ty.is_list() => {}
                        Ok(_) => {
                            let text =
                                format!("`for each` needs a list, and `{reference}` is none");
                            self.wrong(at, step.line, text);
                        }
                        Err(why) => self.wrong(at, step.line, why),
                    }
                }
            }
        }
        if let Some(condition) = &step.when {
            self.condition(at, condition, From::Step(at), "if");
        }
        if let Some(Repeat::Until { until, .. }) = &step.repeat {
            self.condition(at, until, From::Inside(at, false), "until");
        }
        if let Some(condition) = &step.keep_if {
            self.condition(at, condition, From::Inside(at, false), "keep if");
        }
        if let Some(condition) = &step.stop_when {
            self.condition(at, condition, From::Inside(at, true), "stop when");
        }
        match &step.kind {
            Kind::Agent { keep: true, .. } => self.keeps(at),
            Kind::Group {
                next: Some(next), ..
            } if next.line.contains("{{") => {
                let text = "`next` cannot have a value in it; the script reads them from its \
                            standard input";
                self.wrong(at, step.line, text);
            }
            Kind::Uses {
                with,
                flow: Some(flow),
                ..
            } => self.given(at, with, flow),
            _ => {}
        }
        if step.worktree {
            let has_one = |above: &usize| self.plan.nodes[*above].step.worktree;
            let outer = self.plan.around(at).skip(1).find(has_one);
            if let Some(outer) = outer {
                let text = format!(
                    "`worktree` cannot stand inside `{}`, which has one; put it on one of them",
                    self.plan.nodes[outer].step.name
                );
                self.wrong(at, step.line, text);
            }
        }
        self.text(at);
    }

    /// One agent for every round needs rounds that follow each other, and one agent in each.
    fn keeps(&mut self, at: usize) {
        let line = self.plan.nodes[at].step.line;
        for around in self.plan.around_here(at).collect::<Vec<_>>() {
            let step = self.plan.nodes[around].step;
            if in_turn(step) {
                return;
            }
            if at_once_many(step) {
                let text = format!(
                    "`keep agent` needs one agent in each round, and `{}` starts several; put \
                     the loop inside it",
                    step.name
                );
                self.wrong(at, line, text);
                return;
            }
        }
        let text = "`keep agent` is for a step in a loop, such as a group with `repeat`";
        self.wrong(at, line, text);
    }

    /// The names that the step makes: its entry, and its results.
    fn names(&mut self, at: usize) {
        let step = self.plan.nodes[at].step;
        if let Some(each) = &step.each {
            let name = &each.entry;
            let around = self.plan.around_here(at).skip(1);
            let twice = around
                .filter_map(|above| self.plan.nodes[above].step.each.as_ref())
                .any(|each| each.entry == *name);
            if self.plan.given(name, at).is_some() || twice {
                let text = format!("the entry `{name}` needs a name that nothing around it has");
                self.wrong(at, step.line, text);
            }
            if self.plan.named(name, at).is_ok() {
                let text = format!("the entry `{name}` cannot have the name of a step");
                self.wrong(at, step.line, text);
            }
        }
        for field in &step.takes {
            let name = &field.name;
            let around = self.plan.around_here(at).skip(1);
            let is_taken = around
                .map(|above| self.plan.nodes[above].step)
                .any(|above| {
                    let is_entry = above.each.as_ref().is_some_and(|each| each.entry == *name);
                    is_entry || above.takes.iter().any(|other| other.name == *name)
                });
            if self.plan.input(name, at).is_some() || is_taken {
                let text = format!("the input `{name}` needs a name that nothing around it has");
                self.wrong(at, step.line, text);
            }
        }
        let mut reserved = vec!["failed", "kept", "branch"];
        if matches!(step.kind, Kind::Command { .. }) {
            reserved.extend(["passed", "output", "lines"]);
        }
        for output in &step.outputs {
            if reserved.contains(&output.name.as_str()) {
                let text = format!(
                    "a result cannot be called `{}`, which Servo gives",
                    output.name
                );
                self.wrong(at, step.line, text);
            }
        }
    }

    fn count(&mut self, at: usize, count: &Count) {
        let Count::Input(name) = count else {
            return;
        };
        let line = self.plan.nodes[at].step.line;
        match self.plan.input(name, at) {
            Some(input) if input.field.ty != Type::Number => {
                self.wrong(
                    at,
                    line,
                    format!("`{{{{{name}}}}}` has to be a number here"),
                );
            }
            Some(input) if input.optional && input.default.is_none() => {
                let text =
                    format!("the input `{name}` can be left out, so it needs a default here");
                self.wrong(at, line, text);
            }
            Some(_) => {}
            None => {
                let text = format!("`{{{{{name}}}}}` is no input, and only an input can be here");
                self.wrong(at, line, text);
            }
        }
    }

    /// What the step at `at` gives the workflow `flow`.
    fn given(&mut self, at: usize, with: &[(String, With)], flow: &Flow) {
        let line = self.plan.nodes[at].step.line;
        let inputs = &flow.workflow.inputs;
        let counted = counted(&flow.workflow);
        for (name, with) in with {
            let Some(input) = inputs.iter().find(|input| input.field.name == *name) else {
                let known: Vec<_> = inputs.iter().map(|it| it.field.name.as_str()).collect();
                let text = match known.is_empty() {
                    true => format!("`with`: `{}` has no inputs", flow.workflow.name),
                    false => format!(
                        "`with`: `{}` has no input `{name}`, but {}",
                        flow.workflow.name,
                        known.join(", ")
                    ),
                };
                self.wrong(at, line, text);
                continue;
            };
            let wanted = &input.field.ty;
            let given = match with {
                With::Written(text) => {
                    if let Err(why) = wanted.written(text) {
                        self.wrong(at, line, format!("`with`: `{name}` {why}"));
                    }
                    continue;
                }
                With::Name(from) => self.plan.name(from, at).map(|ty| (ty, false)),
                With::Result(reference, all) => self
                    .plan
                    .result(reference, From::Step(at), *all)
                    .map(|found| (found.ty, found.many)),
            };
            match given {
                Err(why) => self.wrong(at, line, format!("`with`: {why}")),
                Ok((ty, many)) if !fits(&ty, many, wanted) => {
                    let text = format!("`with`: `{name}` has to be {}", wanted.wanted());
                    self.wrong(at, line, text);
                }
                Ok(_) if matches!(with, With::Result(..)) && counted.contains(name.as_str()) => {
                    let text = format!(
                        "`with`: `{name}` says how often something runs, which has to be known \
                         when the run starts; give it a number or an input"
                    );
                    self.wrong(at, line, text);
                }
                Ok(_) => {}
            }
        }
        for input in inputs {
            let name = &input.field.name;
            let is_needed = !input.optional && input.default.is_none();
            if is_needed && !with.iter().any(|(given, _)| given == name) {
                let text = format!(
                    "`{}` needs the input `{name}`; give it in `with`",
                    flow.workflow.name
                );
                self.wrong(at, line, text);
            }
        }
    }

    fn text(&mut self, at: usize) {
        let Some((template, first)) = self.plan.nodes[at].step.template() else {
            return;
        };
        let template = match template {
            Ok(template) => template,
            Err(wrong) => {
                for (above, why) in wrong {
                    self.wrong(at, first + above, why);
                }
                return;
            }
        };
        if matches!(self.plan.nodes[at].step.kind, Kind::Command { .. })
            && let Err(why) = crate::shell::check(&template.pieces)
        {
            self.wrong(at, first, format!("`run`: {why}"));
        }
        let mut line = first;
        for piece in &template.pieces {
            let found = match piece {
                Piece::Text(text) => {
                    let lines = text.matches('\n').count();
                    line += u32::try_from(lines).unwrap_or(u32::MAX);
                    continue;
                }
                Piece::Name(name) => self.plan.name(name, at).map(|_| ()),
                Piece::Result { reference, all } => self
                    .plan
                    .result(reference, From::Step(at), *all)
                    .map(|_| ()),
            };
            if let Err(why) = found {
                self.wrong(at, line, why);
            }
        }
    }

    fn condition(&mut self, at: usize, condition: &Condition, from: From, setting: &str) {
        for term in &condition.terms {
            if let Err(why) = self.plan.term(at, term, from) {
                let line = self.plan.nodes[at].step.line;
                self.wrong(at, line, format!("`{setting}`: {why}"));
            }
        }
    }
}

/// Whether something of the type `ty`, or `many` of them, can be what an input that is
/// `wanted` gets. A text may still turn out not to fit.
fn fits(ty: &Type, many: bool, wanted: &Type) -> bool {
    if ty == wanted && !many {
        return true;
    }
    match wanted {
        Type::File => *ty == Type::Image && !many,
        Type::Image => false,
        _ if ty.is_file() && *wanted != Type::Text => false,
        _ => wanted.is_list() == (many || ty.is_list()),
    }
}

#[cfg(test)]
mod tests;
