//! The steps of a workflow with where each stands, and what a name means at each of them.

use std::collections::BTreeSet;

use crate::condition::{Operand, Reference, Term};
use crate::file::{Each, Entries, Input, Kind, Parallel, Repeat, Step, Then, Workflow};
use crate::template::Piece;
use crate::value::{Field, Type};
use crate::words::nearest;

/// One step, with where it stands.
pub(crate) struct Node<'a> {
    pub(crate) step: &'a Step,
    pub(crate) above: Option<usize>,
    /// Its place among the steps beside it.
    place: usize,
    pub(crate) below: Vec<usize>,
}

/// Every step of a workflow, in the order of its file. A step is known by its place in it.
pub(crate) struct Plan<'a> {
    pub(crate) inputs: &'a [Input],
    pub(crate) nodes: Vec<Node<'a>>,
    pub(crate) tops: Vec<usize>,
}

/// What a name stands for.
pub(crate) struct Found {
    pub(crate) ty: Type,
    /// Whether there is one for each of several entries.
    pub(crate) many: bool,
}

/// From where a name is read.
#[derive(Clone, Copy)]
pub(crate) enum From {
    /// Before the step starts, or in its text.
    Step(usize),
    /// Inside the step, once steps in it have ended. With `true`, over all its entries.
    Inside(usize, bool),
}

impl<'a> Plan<'a> {
    pub(crate) fn new(workflow: &'a Workflow) -> Self {
        let mut plan = Self {
            inputs: &workflow.inputs,
            nodes: Vec::new(),
            tops: Vec::new(),
        };
        for (place, step) in workflow.steps.iter().enumerate() {
            let top = plan.add(step, None, place);
            plan.tops.push(top);
        }
        plan
    }

    fn add(&mut self, step: &'a Step, above: Option<usize>, place: usize) -> usize {
        let at = self.nodes.len();
        self.nodes.push(Node {
            step,
            above,
            place,
            below: Vec::new(),
        });
        for (place, inside) in step.steps().iter().enumerate() {
            let below = self.add(inside, Some(at), place);
            self.nodes[at].below.push(below);
        }
        at
    }

    pub(crate) fn term(&self, at: usize, term: &Term, from: From) -> Result<(), String> {
        let found = match &term.left {
            Operand::Name(name) => Found {
                ty: self.name(name, at)?,
                many: false,
            },
            Operand::Result(reference) if reference.result == "failed" => {
                self.failed(reference, from)?
            }
            Operand::Result(reference) => self.result(reference, from, false)?,
            Operand::Written(text) => return Err(format!("`{text}` is not a name")),
        };
        let left = match &term.left {
            Operand::Result(reference) => reference.to_string(),
            Operand::Name(text) | Operand::Written(text) => text.clone(),
        };
        match (found.many, term.many) {
            (true, None) => {
                return Err(format!(
                    "there are many of `{left}`; say `any of`, `all of`, `none of`, `most of`, or \
                     `at least 2 of` before it"
                ));
            }
            (false, Some(_)) => {
                return Err(format!(
                    "there is only one `{left}`, so nothing can be counted"
                ));
            }
            _ => {}
        }
        let ty = found.ty;
        if ty.is_list() {
            return Err(format!(
                "`{left}` is a list, which a condition cannot compare"
            ));
        }
        if term.sign.orders() && ty != Type::Number {
            return Err(format!(
                "only numbers have an order, and `{left}` is {}",
                ty.wanted()
            ));
        }
        match &term.right {
            Operand::Written(text) => {
                let value = ty.value(std::slice::from_ref(text));
                value.map(|_| ()).map_err(|why| format!("`{left}` {why}"))
            }
            Operand::Name(name) => {
                let other = self.name(name, at)?;
                let fits = other == ty || (ty == Type::Text && !other.is_list());
                let wanted = ty.wanted();
                fits.then_some(())
                    .ok_or_else(|| format!("`{{{{{name}}}}}` has to be {wanted}, as `{left}` is"))
            }
            Operand::Result(other) => Err(format!("`{other}` cannot stand behind the sign")),
        }
    }

    /// `Build.failed`, which exists only where the run goes on after a failure.
    fn failed(&self, reference: &Reference, from: From) -> Result<Found, String> {
        let to = self.named(&reference.step)?;
        let goes_on = |step: &Step| step.retry.is_some_and(|retry| retry.then == Then::Skip);
        if !goes_on(self.nodes[to].step) {
            return Err(format!(
                "nothing after `{0}` runs when it has failed; give `{0}` the setting \
                 `retry: 0 or skip`",
                reference.step
            ));
        }
        self.reachable(to, from, reference, false)?;
        Ok(Found {
            ty: Type::YesNo,
            many: self.is_many(to, from),
        })
    }

    // Names.

    pub(crate) fn input(&self, name: &str) -> Option<&'a Input> {
        self.inputs.iter().find(|input| input.field.name == name)
    }

    /// The step at `at` and those around it, from the inside out.
    pub(crate) fn around(&self, at: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(at), |at| self.nodes[*at].above)
    }

    /// The type of the input or entry `name`, as the step at `at` sees it.
    pub(crate) fn name(&self, name: &str, at: usize) -> Result<Type, String> {
        if let Some(input) = self.input(name) {
            return Ok(input.field.ty.clone());
        }
        if self.entry(name, at)?.is_some() {
            return Ok(Type::Text);
        }
        let entries = self
            .around(at)
            .filter_map(|above| self.nodes[above].step.each.as_ref());
        let known = self.inputs.iter().map(|input| input.field.name.as_str());
        let known = known.chain(entries.map(|each| each.entry.as_str()));
        let meant = nearest(name, known).map(|name| format!("; did you mean `{name}`?"));
        Err(format!(
            "`{name}` is neither an input nor an entry of a `for each`{}",
            meant.unwrap_or_default()
        ))
    }

    /// The fields of the entry `name`, which are none for an entry that is a text. The outer
    /// `None` is for a name that is no entry.
    fn entry(&self, name: &str, at: usize) -> Result<Option<Vec<Field>>, String> {
        let above = self.around(at).find(|above| {
            let each = self.nodes[*above].step.each.as_ref();
            each.is_some_and(|each| each.entry == name)
        });
        let Some((above, each)) =
            above.and_then(|above| Some((above, self.nodes[above].step.each.as_ref()?)))
        else {
            return Ok(None);
        };
        let ty = match &each.from {
            Entries::Written(_) => None,
            Entries::Input(input) => self.input(input).map(|input| input.field.ty.clone()),
            // What is wrong with the list is told about the step that has it.
            Entries::Result(from) if from.step == name => None,
            Entries::Result(from) => self
                .result(from, From::Step(above), false)
                .ok()
                .map(|found| found.ty),
        };
        Ok(Some(match ty {
            Some(Type::ListOf(fields)) => fields,
            _ => Vec::new(),
        }))
    }

    pub(crate) fn named(&self, step: &str) -> Result<usize, String> {
        let found = self.nodes.iter().position(|node| node.step.name == step);
        found.ok_or_else(|| {
            let known = self.nodes.iter().map(|node| node.step.name.as_str());
            let meant = nearest(step, known).map(|name| format!("; did you mean `{name}`?"));
            format!("there is no step `{step}`{}", meant.unwrap_or_default())
        })
    }

    /// What `reference` stands for, seen `from` there.
    pub(crate) fn result(
        &self,
        reference: &Reference,
        from: From,
        all: bool,
    ) -> Result<Found, String> {
        let Reference { step, result } = reference;
        let (From::Step(at) | From::Inside(at, _)) = from;
        if let Some(fields) = self.entry(step, at)? {
            let field = fields.iter().find(|field| field.name == *result);
            return match field {
                Some(_) if all => Err(format!("`all` is for results, and `{step}` is an entry")),
                Some(field) => Ok(Found {
                    ty: field.ty.clone(),
                    many: false,
                }),
                None if fields.is_empty() => Err(format!(
                    "the entry `{step}` is a text and has no `{result}`"
                )),
                None => {
                    let names: Vec<_> = fields.iter().map(|field| field.name.as_str()).collect();
                    let names = names.join(", ");
                    Err(format!("the entry `{step}` has no `{result}`, but {names}"))
                }
            };
        }
        let named = self.named(step)?;
        if result == "failed" {
            return Err(format!("`{reference}` is only for conditions"));
        }
        if result == "kept" {
            return self.kept(named, reference, from);
        }
        let (to, ty) = self.gives(named, result).ok_or_else(|| {
            let mut known = BTreeSet::new();
            self.results(named, &mut known);
            let known: Vec<_> = known.into_iter().collect();
            match known.is_empty() {
                true => format!("`{step}` gives no results"),
                false => format!("`{step}` gives no `{result}`, but {}", known.join(", ")),
            }
        })?;
        self.reachable(to, from, reference, all)?;
        Ok(Found {
            ty,
            many: all || self.is_many(to, from),
        })
    }

    /// The entries that a `keep if` let through.
    fn kept(&self, to: usize, reference: &Reference, from: From) -> Result<Found, String> {
        let step = self.nodes[to].step;
        let (Some(each), Some(_)) = (&step.each, &step.keep_if) else {
            return Err(format!(
                "`{reference}` needs a `for each` with `keep if` on `{}`",
                step.name
            ));
        };
        self.reachable(to, from, reference, false)?;
        let ty = match &each.from {
            Entries::Written(_) => Type::List,
            Entries::Input(name) => {
                let input = self.input(name).map(|input| input.field.ty.clone());
                input.unwrap_or(Type::List)
            }
            Entries::Result(list) => match self.result(list, From::Step(to), false)?.ty {
                Type::ListOf(fields) => Type::ListOf(fields),
                _ => Type::List,
            },
        };
        Ok(Found { ty, many: false })
    }

    /// The step at or below `at` that gives `result`, with its type. In a group the one
    /// further down in the file counts.
    pub(crate) fn gives(&self, at: usize, result: &str) -> Option<(usize, Type)> {
        let node = &self.nodes[at];
        if node.step.worktree && result == "branch" {
            return Some((at, Type::Text));
        }
        let own = node.step.outputs.iter().find(|field| field.name == result);
        if let Some(own) = own {
            return Some((at, own.ty.clone()));
        }
        let ty = match (&node.step.kind, result) {
            (Kind::Ask { choices, .. }, "answer") => Type::OneOf(choices.clone()),
            (Kind::Ask { .. }, "comment") => Type::Text,
            (Kind::Command { .. }, "passed") => Type::YesNo,
            (Kind::Command { .. }, "output") => Type::Text,
            (Kind::Command { .. }, "lines") => Type::List,
            (Kind::Agent { .. }, "answer") if node.step.outputs.is_empty() => Type::Text,
            _ => {
                let mut below = node.below.iter().rev();
                return below.find_map(|below| self.gives(*below, result));
            }
        };
        Some((at, ty))
    }

    fn results(&self, at: usize, into: &mut BTreeSet<String>) {
        let node = &self.nodes[at];
        into.extend(node.step.outputs.iter().map(|field| field.name.clone()));
        into.extend(node.step.worktree.then(|| "branch".to_owned()));
        match &node.step.kind {
            Kind::Command { .. } => {
                into.extend(["passed", "output", "lines"].map(str::to_owned));
            }
            Kind::Ask { .. } => into.extend(["answer", "comment"].map(str::to_owned)),
            Kind::Agent { .. } if node.step.outputs.is_empty() => {
                into.insert("answer".to_owned());
            }
            _ => {}
        }
        for below in &node.below {
            self.results(*below, into);
        }
    }

    /// The commands whose result `name` something reads.
    pub(crate) fn readers(&self, name: &str) -> BTreeSet<usize> {
        let mut read = BTreeSet::new();
        let mut note = |reference: &Reference| {
            if reference.result == name
                && let Ok(step) = self.named(&reference.step)
                && let Some((step, _)) = self.gives(step, name)
            {
                read.insert(step);
            }
        };
        for Node { step, .. } in &self.nodes {
            if let Some(Each {
                from: Entries::Result(from),
                ..
            }) = &step.each
            {
                note(from);
            }
            let until = match &step.repeat {
                Some(Repeat::Until { until, .. }) => Some(until),
                _ => None,
            };
            for condition in [&step.when, &step.keep_if, &step.stop_when]
                .into_iter()
                .flatten()
                .chain(until)
            {
                for term in &condition.terms {
                    if let Operand::Result(reference) = &term.left {
                        note(reference);
                    }
                }
            }
            if let Some((Ok(template), _)) = step.template() {
                for piece in &template.pieces {
                    if let Piece::Result { reference, .. } = piece {
                        note(reference);
                    }
                }
            }
        }
        read
    }

    // Order.

    /// Whether the step at `to` can have ended by the time that `from` reads it.
    fn reachable(
        &self,
        to: usize,
        from: From,
        reference: &Reference,
        all: bool,
    ) -> Result<(), String> {
        let looped = |at: usize| self.around(at).any(|at| in_turn(self.nodes[at].step));
        if all && !looped(to) {
            return Err(format!(
                "`all` is for a step that runs again and again, and `{}` runs in no such loop",
                self.nodes[to].step.name
            ));
        }
        let at = match from {
            From::Step(at) => at,
            From::Inside(at, _) => {
                return if self.around(to).any(|around| around == at) {
                    Ok(())
                } else {
                    Err(format!(
                        "`{reference}` has to be a result of `{}` or of a step below it",
                        self.nodes[at].step.name
                    ))
                };
            }
        };
        let inner: Vec<usize> = self.around(at).collect();
        let shared = self.around(to).find(|around| inner.contains(around));
        // The steps in the innermost group that both are in: the one that reads, and the one
        // that is read.
        let side = |of: usize| self.around(of).take_while(|at| Some(*at) != shared).last();
        let before = match (side(to), side(at)) {
            (Some(to), Some(at)) => {
                let together = shared.is_some_and(|shared| {
                    let kind = &self.nodes[shared].step.kind;
                    matches!(
                        kind,
                        Kind::Group {
                            parallel: Parallel::Yes,
                            ..
                        }
                    )
                });
                if !together && self.nodes[to].place < self.nodes[at].place {
                    return Ok(());
                }
                if together {
                    "at the same time as"
                } else {
                    "after"
                }
            }
            // One of them is inside the other, or they are the same.
            _ => "together with",
        };
        // In a loop, the round before has what is not there yet in this one.
        if shared.is_some_and(looped) {
            return Ok(());
        }
        Err(format!(
            "`{reference}` is not there yet, because `{}` runs {before} this step",
            self.nodes[to].step.name
        ))
    }

    /// Whether the step at `to` has several results, seen `from` there.
    pub(crate) fn is_many(&self, to: usize, from: From) -> bool {
        let (inner, over) = match from {
            From::Step(at) => (self.around(at).collect::<Vec<_>>(), None),
            From::Inside(at, all) => (self.around(at).collect(), all.then_some(at)),
        };
        self.around(to)
            .filter(|at| !inner.contains(at) || over == Some(*at))
            .any(|at| at_once_many(self.nodes[at].step))
    }
}

/// Whether it runs again after it has ended.
pub(crate) fn in_turn(step: &Step) -> bool {
    match &step.repeat {
        Some(Repeat::Times { parallel, .. }) => *parallel == Parallel::No,
        Some(Repeat::Until { .. }) => true,
        None => false,
    }
}

/// Whether it runs for several entries, so that one name has several results.
pub(crate) fn at_once_many(step: &Step) -> bool {
    let parallel = matches!(
        step.repeat,
        Some(Repeat::Times {
            parallel: Parallel::Yes,
            ..
        })
    );
    step.each.is_some() || parallel
}
