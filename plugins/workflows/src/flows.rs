//! The other workflows that the steps of one run, and the files that each step goes by.
//!
//! A workflow that a step runs becomes part of the one that is started: its steps stand below
//! that step, as those of a group do, under names that begin with its name.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::file::{Flow, Kind, Problem, Step, With, Workflow, parse};
use crate::folder::{FILE, Place, fits, read_text, there};

/// The folder in that of a workflow where it has others of its own.
const HELD: &str = "workflows";

/// The most workflows that one leads to, itself included.
const LEVELS: usize = 3;

/// Where the workflows are that one names under `uses`.
pub(crate) type Elsewhere<'a> = &'a dyn Fn(&str) -> Option<Place>;

/// The folder where a run has the workflows that the one in `folder` names under `uses`.
pub(crate) fn beside(folder: &Path) -> PathBuf {
    let mut name = folder.file_name().unwrap_or_default().to_owned();
    name.push(".uses");
    folder.with_file_name(name)
}

/// The workflow in the copy at `folder`, with those that it runs.
///
/// # Errors
///
/// What is wrong with their files.
pub(crate) fn read_copy(folder: &Path) -> std::io::Result<Result<Workflow, Vec<Problem>>> {
    let at = Place::of_run(folder)?;
    let text = read_text(&at)?;
    let elsewhere = |name: &str| Some(Place::of_run(&beside(folder)).ok()?.join(name));
    Ok(parse(&text).and_then(|workflow| resolve(workflow, &at, &elsewhere)))
}

/// Put the workflows that `workflow` in `at` runs into the steps that run them.
///
/// # Errors
///
/// Every one that is not there, that cannot be read, or that leads back to itself.
pub(crate) fn resolve(
    mut workflow: Workflow,
    at: &Place,
    elsewhere: Elsewhere<'_>,
) -> Result<Workflow, Vec<Problem>> {
    let mut look = Look {
        elsewhere,
        way: vec![Here {
            name: workflow.name.clone(),
            at: at.clone(),
            how: How::Started,
            shown: workflow.name.clone(),
        }],
        problems: Vec::new(),
    };
    for name in &workflow.workflows {
        if (look.elsewhere)(name).is_none_or(|at| !there(&at)) {
            look.wrong(1, None, format!("there is no workflow `{name}` to use"));
        }
    }
    let uses = std::mem::take(&mut workflow.workflows);
    look.steps(&mut workflow.steps, &uses);
    workflow.workflows = uses;
    let mut problems = look.problems;
    if problems.is_empty() {
        return Ok(workflow);
    }
    problems.sort();
    problems.dedup();
    Err(problems)
}

/// How a workflow came to be run.
#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    /// Somebody started it.
    Started,
    /// The one that names it has it in its folder.
    Held,
    /// The one that names it `uses` it.
    Used,
}

/// A workflow on the way to one that a step runs.
struct Here {
    name: String,
    at: Place,
    how: How,
    /// What its folder is called in a message.
    shown: String,
}

struct Look<'a> {
    elsewhere: Elsewhere<'a>,
    /// From the one that was started to the one that is looked at.
    way: Vec<Here>,
    problems: Vec<Problem>,
}

impl Look<'_> {
    fn here(&self) -> &Here {
        // The one that was started is always on the way.
        &self.way[self.way.len() - 1]
    }

    /// What the file of the workflow that is looked at is told as, unless it is the first.
    fn of(&self) -> Option<String> {
        (self.way.len() > 1).then(|| self.here().shown.clone())
    }

    fn wrong(&mut self, line: u32, step: Option<&str>, text: String) {
        let of = self.of();
        self.problems.push(Problem {
            line,
            step: step.map(str::to_owned),
            text,
            of,
        });
    }

    fn steps(&mut self, steps: &mut [Step], uses: &[String]) {
        for step in steps {
            match &mut step.kind {
                Kind::Group { steps, .. } => self.steps(steps, uses),
                Kind::Uses { name, flow, .. } => match self.flow(name, uses) {
                    Ok(Some(mut found)) => {
                        renamed(&mut found.workflow.steps, &step.name);
                        *flow = Some(Box::new(found));
                    }
                    Ok(None) => {}
                    Err(why) => self.wrong(step.line, Some(&step.name), why),
                },
                _ => {}
            }
        }
    }

    /// The workflow that a step names. `None` when what is wrong with it was told already.
    fn flow(&mut self, name: &str, uses: &[String]) -> Result<Option<Flow>, String> {
        let next = self.find(name, uses)?;
        let is_same = |here: &&Here| {
            let by_name = here.how != How::Held && next.how == How::Used && here.name == name;
            by_name || here.at == next.at
        };
        let names = self.way.iter().map(|here| here.name.as_str());
        let way = names.chain([name]).collect::<Vec<_>>().join(" > ");
        if self.way.iter().any(|here| is_same(&here)) {
            return Err(format!("the workflow `{name}` leads back to itself: {way}"));
        }
        if self.way.len() == LEVELS {
            return Err(format!(
                "at most {LEVELS} workflows can run inside each other, and this is one more: {way}"
            ));
        }
        self.way.push(next);
        let read = self.read();
        self.way.pop();
        Ok(read)
    }

    /// Where the workflow is that a step of the one that is looked at names.
    fn find(&self, name: &str, uses: &[String]) -> Result<Here, String> {
        let here = self.here();
        let held = |by: &Here| Here {
            name: name.to_owned(),
            at: by.at.join(HELD).join(name),
            how: How::Held,
            shown: format!("{}/{HELD}/{name}", by.shown),
        };
        let own = held(here);
        if there(&own.at) {
            return Ok(own);
        }
        if here.how == How::Held {
            // What holds it is the one before it, unless that is one beside it.
            let mut holders = self.way.iter().rev().skip(1);
            let beside = holders.find(|by| by.how != How::Held).map(held);
            if let Some(beside) = beside.filter(|beside| there(&beside.at)) {
                return Ok(beside);
            }
        }
        if uses.iter().any(|used| used == name)
            && let Some(at) = (self.elsewhere)(name).filter(there)
        {
            return Ok(Here {
                name: name.to_owned(),
                at,
                how: How::Used,
                shown: name.to_owned(),
            });
        }
        Err(match self.way.len() {
            1 => format!(
                "there is no workflow `{name}`; put it in `{HELD}/{name}/`, or name one that is \
                 there anyway under `uses`, as in `uses: {{ workflows: [{name}] }}`"
            ),
            _ => format!("there is no workflow `{name}` in `{HELD}/`"),
        })
    }

    /// Read the workflow at the end of the way, with those that it runs.
    fn read(&mut self) -> Option<Flow> {
        let (name, at) = (self.here().name.clone(), self.here().at.clone());
        let read = match read_text(&at) {
            Ok(text) => parse(&text).and_then(|workflow| fits(workflow, &name)),
            Err(error) => {
                self.wrong(1, None, error.to_string());
                return None;
            }
        };
        let mut workflow = match read {
            Ok(workflow) => workflow,
            Err(problems) => {
                let of = self.of();
                let problems = problems.into_iter();
                self.problems.extend(problems.map(|problem| Problem {
                    of: of.clone(),
                    ..problem
                }));
                return None;
            }
        };
        if !workflow.workflows.is_empty() {
            let text = "`uses: workflows` works only in the workflow that is started; put what \
                        this one runs in its own `workflows/`";
            self.wrong(1, None, text.to_owned());
        }
        if self.here().how == How::Held && at.join(HELD).path().is_dir() {
            let text = format!(
                "it is in the `{HELD}/` of another workflow, so it cannot have a `{HELD}/` too"
            );
            self.wrong(1, None, text);
        }
        self.steps(&mut workflow.steps, &[]);
        let holder = self.way.iter().rev().skip(1).find(|by| by.how != How::Held);
        let holder = holder.filter(|_| self.here().how == How::Held);
        Some(Flow {
            folder: at.path(),
            holder: holder.map(|by| by.at.path()),
            shown: self.here().shown.clone(),
            workflow,
        })
    }
}

/// Have the names of `steps` begin with that of the step that runs them.
fn renamed(steps: &mut [Step], above: &str) {
    for step in steps {
        step.name = format!("{above}/{}", step.name);
        match &mut step.kind {
            Kind::Group { steps, .. } => renamed(steps, above),
            Kind::Uses {
                flow: Some(flow), ..
            } => renamed(&mut flow.workflow.steps, above),
            _ => {}
        }
    }
}

/// The folders that a step goes by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Folders {
    /// That of the workflow whose step it is.
    pub(crate) own: PathBuf,
    /// That of the workflow which has it in its folder.
    pub(crate) holder: Option<PathBuf>,
}

impl Folders {
    pub(crate) fn only(own: PathBuf) -> Self {
        Self { own, holder: None }
    }
}

impl Folders {
    /// The same ones as they were prepared: `prepared` has the prepared folder of each copy that
    /// has one.
    pub(crate) fn at_prepared(self, prepared: &BTreeMap<PathBuf, PathBuf>) -> Self {
        let of = |folder: PathBuf| {
            // The innermost one, since one that another holds can have its own.
            let near = folder.ancestors().find_map(|above| {
                let ready = prepared.get(above)?;
                Some(match folder.strip_prefix(above) {
                    Ok(below) if !below.as_os_str().is_empty() => ready.join(below),
                    _ => ready.clone(),
                })
            });
            near.unwrap_or(folder)
        };
        Self {
            own: of(self.own),
            holder: self.holder.map(of),
        }
    }
}

impl Flow {
    /// The folders that the steps of this workflow go by.
    pub(crate) fn folders(&self) -> Folders {
        Folders {
            own: self.folder.clone(),
            holder: self.holder.clone(),
        }
    }
}

/// Call `with` for each step of `workflow` in `folder` and of the workflows that it runs, in
/// the order of the files.
pub(crate) fn each_step<'a>(
    workflow: &'a Workflow,
    folder: &Path,
    with: &mut dyn FnMut(&'a Step, &Folders, Option<&'a Flow>),
) {
    fn each<'a>(
        steps: &'a [Step],
        folders: &Folders,
        flow: Option<&'a Flow>,
        with: &mut dyn FnMut(&'a Step, &Folders, Option<&'a Flow>),
    ) {
        for step in steps {
            with(step, folders, flow);
            match &step.kind {
                Kind::Uses {
                    flow: Some(flow), ..
                } => each(step.steps(), &flow.folders(), Some(flow), with),
                _ => each(step.steps(), folders, flow, with),
            }
        }
    }
    let folders = Folders::only(folder.to_path_buf());
    each(&workflow.steps, &folders, None, with);
}

/// A workflow whose `setup` makes a folder ready.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Prepares {
    /// What it is called in a message.
    pub(crate) shown: String,
    /// The copy of its files.
    pub(crate) folder: PathBuf,
    pub(crate) line: String,
}

/// Those of `workflow` in `folder` and the ones that it runs, each once.
pub(crate) fn prepares(workflow: &Workflow, folder: &Path) -> Vec<Prepares> {
    let mut found: Vec<Prepares> = Vec::new();
    let mut add = |workflow: &Workflow, shown: &str, folder: &Path| {
        if let Some((line, _)) = &workflow.setup
            && !found.iter().any(|it| it.folder == folder)
        {
            found.push(Prepares {
                shown: shown.to_owned(),
                folder: folder.to_path_buf(),
                line: line.clone(),
            });
        }
    };
    add(workflow, &workflow.name, folder);
    each_step(workflow, folder, &mut |step, _, _| {
        if let Kind::Uses {
            flow: Some(flow), ..
        } = &step.kind
        {
            add(&flow.workflow, &flow.shown, &flow.folder);
        }
    });
    found
}

impl Workflow {
    /// Whether it or one that it runs has a `setup`.
    pub(crate) fn is_prepared_first(&self) -> bool {
        !prepares(self, Path::new("")).is_empty()
    }
}

/// The inputs of `workflow` that say how often something in it runs, directly or in a workflow
/// that it runs.
pub(crate) fn counted(workflow: &Workflow) -> BTreeSet<&str> {
    let mut counted = BTreeSet::new();
    let mut open: Vec<&Step> = workflow.steps.iter().collect();
    while let Some(step) = open.pop() {
        counted.extend(step.counts().filter_map(|count| match count {
            crate::file::Count::Input(name) => Some(name.as_str()),
            crate::file::Count::Fixed(_) => None,
        }));
        match &step.kind {
            Kind::Uses {
                with,
                flow: Some(flow),
                ..
            } => {
                let inner = self::counted(&flow.workflow);
                counted.extend(with.iter().filter_map(|(to, with)| match with {
                    With::Name(name) if inner.contains(to.as_str()) => Some(name.as_str()),
                    _ => None,
                }));
            }
            _ => open.extend(step.steps()),
        }
    }
    counted
}

/// The file that `problem` is in, where `name` is the workflow that was looked at.
pub(crate) fn file_of(name: &str, problem: &Problem) -> String {
    format!("{}/{FILE}", problem.of.as_deref().unwrap_or(name))
}

#[cfg(test)]
mod tests;
