//! Groups whose steps a script starts: what the script is told, and what it can answer.
//!
//! The script is asked when the group starts and each time one of its steps has ended. It
//! keeps nothing, so asking it again is always safe.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json, json};

use crate::given::{self, Given as Handed};
use crate::plan::{From, Plan};
use crate::value::Value;

use super::see::{Place, View};
use super::{Action, Given, Progress, Record, Run, Stage};

/// How far the script of a group is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Grows {
    /// Whether it is asked just now.
    pub(super) asked: bool,
    /// How many steps of the group had ended when it was asked last.
    pub(super) heard: Option<usize>,
    /// What the group gives once its last step has ended. Nothing more starts then.
    pub(super) finish: Option<BTreeMap<String, Value>>,
}

/// What a script answered.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Answer {
    /// Start these steps, by their place in the plan, with what each is given.
    Add(Vec<(usize, BTreeMap<String, Given>)>),
    /// End the group with these results.
    Finish(BTreeMap<String, Value>),
}

/// How a step of the group went, as its script is told.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Went {
    Finished,
    Running,
    Failed,
    Skipped,
}

impl Stage {
    /// Whether nothing of it goes on any more.
    pub(super) fn is_over(&self) -> bool {
        !matches!(self.state, Progress::Waiting | Progress::Running)
    }

    fn went(&self) -> Went {
        let all = |state: Progress| {
            !self.lanes.is_empty() && self.lanes.iter().all(|lane| lane.state == state)
        };
        match self.state {
            Progress::Waiting | Progress::Running => Went::Running,
            Progress::Skipped => Went::Skipped,
            Progress::Finished if all(Progress::Skipped) => Went::Skipped,
            Progress::Finished if !all(Progress::Failed) => Went::Finished,
            _ => Went::Failed,
        }
    }
}

impl Record {
    /// Whether the script of a group started `stage`.
    pub(super) fn is_grown(&self, stage: usize) -> bool {
        let inside = self.stages[stage].inside;
        inside.is_some_and(|work| self.works[work].grows.is_some())
    }

    /// The groups whose scripts are asked just now.
    pub(super) fn asked(&self) -> Vec<usize> {
        let works = self.works.iter().enumerate();
        let asked = works.filter(|(_, work)| {
            work.state == Progress::Running && work.grows.as_ref().is_some_and(|it| it.asked)
        });
        asked.map(|(at, _)| at).collect()
    }
}

impl Run {
    /// Whether `work` is a group whose script is asked just now.
    pub(crate) fn is_asked(&self, work: usize) -> bool {
        self.record.asked().contains(&work)
    }

    /// What the script of the group `work` is told. A path begins at `base`.
    pub(crate) fn told(&self, work: usize, base: &Path) -> Json {
        self.told_with_files(work, base).0
    }

    /// [`told`](Self::told), with each file in it by the path that the script reads.
    fn told_with_files(&self, work: usize, base: &Path) -> (Json, BTreeMap<String, Value>) {
        let mut files = BTreeMap::new();
        let mut shown = |value: &Value| match value {
            Value::File(path) | Value::Image(path) => {
                let path = base.join(path).display().to_string();
                files.insert(path.clone(), value.clone());
                Json::from(path)
            }
            value => value.json(),
        };
        let plan = Plan::new(&self.workflow);
        let view = View {
            plan: &plan,
            inputs: &self.inputs,
            record: &self.record,
        };
        let record = &self.record.works[work];
        let group = self.record.stages[record.stage].step;
        let place = Place {
            from: From::Step(group),
            work: Some(work),
            lane: None,
            stage: None,
        };
        let names = plan.names(group).into_iter();
        let inputs = names.filter_map(|name| {
            let given = view.name(name, place)?;
            Some((name.to_owned(), shown(&given.value)))
        });
        let inputs: Map<String, Json> = inputs.collect();
        let mut told = json!({
            "inputs": inputs,
            "steps": plan.nodes[group]
                .below
                .iter()
                .map(|step| plan.nodes[*step].step.heading())
                .collect::<Vec<_>>(),
            "finished": [],
            "running": [],
            "failed": [],
            "skipped": [],
            "steps_left": self.steps_left(work),
        });
        for at in &record.stages {
            let stage = &self.record.stages[*at];
            let given = stage.given.iter();
            let given = given.map(|(name, given)| (name.clone(), shown(&given.value)));
            let mut step = json!({
                "step": plan.nodes[stage.step].step.heading(),
                "inputs": given.collect::<Map<_, _>>(),
            });
            let into = match stage.went() {
                Went::Finished => {
                    let gave = view.gave(*at).into_iter();
                    let gave = gave.map(|(name, value)| (name, shown(&value)));
                    step["outputs"] = Json::Object(gave.collect());
                    "finished"
                }
                Went::Running => "running",
                Went::Failed => "failed",
                Went::Skipped => "skipped",
            };
            if let Some(into) = told[into].as_array_mut() {
                into.push(step);
            }
        }
        (told, files)
    }

    /// How many steps the script of the group `work` may still start.
    fn steps_left(&self, work: usize) -> usize {
        let plan = Plan::new(&self.workflow);
        let record = &self.record.works[work];
        let stage = &self.record.stages[record.stage];
        let view = View {
            plan: &plan,
            inputs: &self.inputs,
            record: &self.record,
        };
        let next = plan.nodes[stage.step].step.next();
        let most = next.map_or(0, |next| view.count(&next.most, stage.inside));
        most.saturating_sub(record.stages.len())
    }

    /// Read what the script of the group `work` printed.
    ///
    /// # Errors
    ///
    /// Everything that is wrong with it. No part of it counts then.
    pub(crate) fn read_answer(
        &self,
        work: usize,
        printed: &str,
        base: &Path,
    ) -> Result<Answer, String> {
        const SHAPE: &str = "its script has to print one JSON object, either `{\"add\": [...]}` \
             or `{\"finish\": {...}}`, and nothing else to standard output";
        let said: Map<String, Json> =
            serde_json::from_str(printed.trim()).map_err(|_| SHAPE.to_owned())?;
        let (_, files) = self.told_with_files(work, base);
        let plan = Plan::new(&self.workflow);
        let group = self.record.stages[self.record.works[work].stage].step;
        let mut said = said.into_iter();
        match (said.next(), said.next()) {
            (Some((what, Json::Object(outputs))), None) if what == "finish" => {
                let outputs = values(&plan.nodes[group].step.outputs, outputs, &files);
                let outputs = outputs.map_err(|wrong| {
                    format!(
                        "its script finished with wrong results: {}",
                        wrong.join("; ")
                    )
                })?;
                Ok(Answer::Finish(outputs))
            }
            (Some((what, Json::Array(steps))), None) if what == "add" => {
                let left = self.steps_left(work);
                if steps.len() > left {
                    return Err(format!(
                        "its script started {} steps, and {left} are left",
                        steps.len()
                    ));
                }
                let below = &plan.nodes[group].below;
                let mut added = Vec::new();
                let mut wrong = Vec::new();
                for step in steps {
                    match added_step(&plan, below, step, &files) {
                        Ok(step) => added.push(step),
                        Err(why) if wrong.contains(&why) => {}
                        Err(why) => wrong.push(why),
                    }
                }
                match wrong.is_empty() {
                    true => Ok(Answer::Add(added)),
                    false => Err(format!(
                        "its script started a wrong step: {}",
                        wrong.join("; ")
                    )),
                }
            }
            _ => Err(SHAPE.to_owned()),
        }
    }

    /// Say what the script of the group `work` answered, or why it has no answer, and get what
    /// follows. Nothing does when the group has ended meanwhile.
    pub(crate) fn answered(&mut self, work: usize, answer: Result<Answer, String>) -> Vec<Action> {
        if !self.is_asked(work) {
            return Vec::new();
        }
        let over = |record: &Record| {
            let stages = record.works[work].stages.iter();
            stages.filter(|at| record.stages[**at].is_over()).count()
        };
        let is_idle = over(&self.record) == self.record.works[work].stages.len();
        let begun = self.record.works[work].stages.len();
        let Some(grows) = &mut self.record.works[work].grows else {
            return Vec::new();
        };
        grows.asked = false;
        // One that is asked again anyway can say more then.
        let is_last_word = is_idle && grows.heard == Some(begun);
        let has_finished = grows.finish.is_some();
        let failed = match answer {
            Err(why) => Some(why),
            Ok(Answer::Finish(results)) => {
                if let Some(grows) = &mut self.record.works[work].grows {
                    grows.finish = Some(results);
                }
                None
            }
            Ok(Answer::Add(_)) if has_finished => None,
            Ok(Answer::Add(steps)) if steps.is_empty() && is_last_word => Some(
                "its script started nothing while nothing ran, and did not finish either"
                    .to_owned(),
            ),
            Ok(Answer::Add(steps)) => {
                for (step, given) in steps {
                    let stage = self.record.stage(step, Some(work));
                    self.record.stages[stage].given = given;
                    self.record.works[work].stages.push(stage);
                }
                None
            }
        };
        if let Some(why) = failed {
            let work = &mut self.record.works[work];
            work.state = Progress::Failed;
            work.reason = Some(why);
        }
        self.advance()
    }
}

/// A step that a script starts: its place in the plan, and what it is given.
fn added_step(
    plan: &Plan<'_>,
    below: &[usize],
    step: Json,
    files: &BTreeMap<String, Value>,
) -> Result<(usize, BTreeMap<String, Given>), String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Added {
        step: String,
        #[serde(default)]
        inputs: Map<String, Json>,
    }
    let Added { step, inputs } = serde_json::from_value(step)
        .map_err(|_| "a step is written as `{\"step\": \"Name\", \"inputs\": {...}}`".to_owned())?;
    let heading = |at: &usize| plan.nodes[*at].step.heading();
    let at = below.iter().find(|at| heading(at) == step).ok_or_else(|| {
        let known: Vec<_> = below.iter().map(heading).collect();
        format!("the group has no step `{step}`, but {}", known.join(", "))
    })?;
    let values = values(&plan.nodes[*at].step.takes, inputs, files)
        .map_err(|wrong| format!("{step}: {}", wrong.join(", ")))?;
    let given = values.into_iter().map(|(name, value)| {
        let given = Given {
            value,
            from_step: true,
        };
        (name, given)
    });
    Ok((*at, given.collect()))
}

/// The value of each of `fields` from what a script wrote for it. A file has to be one of
/// `files`.
fn values(
    fields: &[crate::value::Field],
    written: Map<String, Json>,
    files: &BTreeMap<String, Value>,
) -> Result<BTreeMap<String, Value>, Vec<String>> {
    let written = written.into_iter().filter(|(_, value)| !value.is_null());
    let given: Handed = given::of(written.collect());
    let mut values = super::repair::fitting(fields, &given)?;
    let mut wrong = Vec::new();
    for (name, value) in &mut values {
        let path = match &*value {
            Value::File(path) | Value::Image(path) => path.clone(),
            _ => continue,
        };
        match files.get(&path) {
            Some(Value::Image(path)) if matches!(value, Value::Image(_)) => {
                *value = Value::Image(path.clone());
            }
            Some(Value::File(path) | Value::Image(path)) if matches!(value, Value::File(_)) => {
                *value = Value::File(path.clone());
            }
            Some(_) => wrong.push(format!("{name} has to be an image, and {path} is none")),
            None => wrong.push(format!(
                "{name} is the file {path}, which is none of those that the script was given"
            )),
        }
    }
    if wrong.is_empty() {
        Ok(values)
    } else {
        Err(wrong)
    }
}
