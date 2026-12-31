//! How a run of a workflow stands, and what the log says of it.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg(feature = "plugin")]
use crate::protocol::view::WorkflowNote;

/// The plugin that writes [`WorkflowNews`].
const PLUGIN: &str = "workflows";

/// What stands before the kind of its events.
const KIND: &str = "workflow.";

/// Where a run is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkflowState {
    /// Its files are being made ready, and no step runs yet.
    Preparing,
    /// Steps run, or are about to.
    Running,
    /// Only a repair or an answer lets it go on.
    Blocked,
    /// It was cut off when Servo exited.
    Interrupted,
    /// A limit stopped it.
    Limited,
    /// Its last step is done.
    Finished,
    /// It cannot go on.
    Failed,
    /// Somebody stopped it.
    Stopped,
    /// One that this build does not know.
    #[serde(other)]
    Unknown,
}

impl WorkflowState {
    /// The word a listing and the log spell the state with.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        crate::protocol::wire_name(&self)
    }

    /// Whether it goes on by itself.
    #[must_use]
    pub fn is_live(self) -> bool {
        matches!(self, Self::Preparing | Self::Running)
    }

    /// Whether nothing can come of it any more, so that another run may start.
    #[must_use]
    pub fn is_over(self) -> bool {
        matches!(self, Self::Finished | Self::Failed | Self::Stopped)
    }
}

impl std::fmt::Display for WorkflowState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Where a run is, for a line that is always in view.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkflowAt {
    /// The step, as a person reads it: `Judge #2`. Where many run at once it is their group and
    /// how far that is: `Convert 3 of 12`.
    pub step: String,
    /// Whether a step waits for a decision.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waits: bool,
}

impl WorkflowAt {
    #[must_use]
    pub fn new(step: impl Into<String>, waits: bool) -> Self {
        Self {
            step: step.into(),
            waits,
        }
    }
}

/// The run that a session has going.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RunningWorkflow {
    pub name: String,
    /// Absent before the first step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<WorkflowAt>,
}

impl RunningWorkflow {
    #[must_use]
    pub fn new(name: impl Into<String>, at: Option<WorkflowAt>) -> Self {
        Self {
            name: name.into(),
            at,
        }
    }
}

/// What the log says of a run, as a `plugin.event`, from which every surface draws a line of
/// the conversation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkflowNews {
    /// The owner asked for a run with a slash command. It comes before everything else about
    /// that start, once something comes of it.
    #[non_exhaustive]
    Asked {
        workflow: String,
        /// What they typed, with the values that a form added.
        line: String,
        /// The inputs that it gives a value.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        inputs: Vec<WorkflowGiven>,
    },
    /// The check before a start found something, and the owner said what to do about it.
    #[non_exhaustive]
    Checked {
        workflow: String,
        /// What it found.
        wrong: String,
        /// The owner's choice, in the words that they read.
        answer: String,
    },
    /// A run began.
    #[non_exhaustive]
    Started {
        workflow: String,
        /// The number of the run in its session.
        run: u32,
        /// The steps that are not in a group.
        steps: Vec<String>,
        /// All of them as a Mermaid flowchart from left to right.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diagram: Option<String>,
    },
    #[non_exhaustive]
    StepFailed {
        workflow: String,
        run: u32,
        step: String,
        /// What it was working on, when it is one of many.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entry: Option<String>,
        reason: String,
    },
    /// A step asks the owner something.
    #[non_exhaustive]
    Question {
        workflow: String,
        run: u32,
        step: String,
        question: String,
    },
    /// The owner answered the question of a step.
    #[non_exhaustive]
    Answered {
        workflow: String,
        run: u32,
        step: String,
        /// The question again, for a surface that shows other things between the two.
        question: String,
        /// The choice, with what they wrote beside it: `go ahead: use a merge commit`.
        answer: String,
    },
    /// A run was cut off, and goes on when somebody says so.
    #[non_exhaustive]
    Paused {
        workflow: String,
        run: u32,
        /// [`Interrupted`](WorkflowState::Interrupted) or [`Limited`](WorkflowState::Limited).
        state: WorkflowState,
        reason: String,
    },
    /// It goes on.
    #[non_exhaustive]
    Resumed {
        workflow: String,
        run: u32,
        /// Whether the owner said so, and not the model.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        by_owner: bool,
    },
    /// It goes on by another version of its workflow.
    #[non_exhaustive]
    Changed {
        workflow: String,
        run: u32,
        /// What differs: names of steps, and of settings for the whole run.
        what: Vec<String>,
    },
    /// The owner repaired a step that had failed.
    #[non_exhaustive]
    Repaired {
        workflow: String,
        run: u32,
        step: String,
        how: WorkflowRepair,
    },
    #[non_exhaustive]
    Ended {
        workflow: String,
        run: u32,
        state: WorkflowState,
        /// Why it did not finish.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_micros: Option<u64>,
        /// Whether the owner stopped it. Otherwise the model did, when it was stopped.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        by_owner: bool,
    },
}

/// What the owner did about a step that had failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkflowRepair {
    /// It runs again.
    Redo,
    /// The run goes on without it.
    Skip,
}

/// How a part of a line about a workflow is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkflowInk {
    Plain,
    /// The name of the workflow.
    Name,
    /// Why something went wrong.
    Wrong,
    /// A sign that only keeps two things apart.
    Dim,
}

/// What stands below the line of a start, whoever started it.
pub const WORKFLOW_STARTED: [&str; 2] = [
    "This session now coordinates it, and wakes by itself when a step needs a decision and when \
     the run ends.",
    "You can keep working here. One workflow runs at a time: /workflows shows it and stops it.",
];

impl WorkflowNews {
    #[must_use]
    pub fn asked(workflow: impl Into<String>, line: impl Into<String>) -> Self {
        Self::Asked {
            workflow: workflow.into(),
            line: line.into(),
            inputs: Vec::new(),
        }
    }

    /// A line with the `inputs` that it gives.
    #[must_use]
    pub fn with_inputs(mut self, given: Vec<WorkflowGiven>) -> Self {
        if let Self::Asked { inputs, .. } = &mut self {
            *inputs = given;
        }
        self
    }

    #[must_use]
    pub fn checked(
        workflow: impl Into<String>,
        wrong: impl Into<String>,
        answer: impl Into<String>,
    ) -> Self {
        Self::Checked {
            workflow: workflow.into(),
            wrong: wrong.into(),
            answer: answer.into(),
        }
    }

    #[must_use]
    pub fn started(workflow: impl Into<String>, run: u32, steps: Vec<String>) -> Self {
        Self::Started {
            workflow: workflow.into(),
            run,
            steps,
            diagram: None,
        }
    }

    /// A start with the drawing of its steps.
    #[must_use]
    pub fn with_diagram(mut self, mermaid: impl Into<String>) -> Self {
        if let Self::Started { diagram, .. } = &mut self {
            *diagram = Some(mermaid.into());
        }
        self
    }

    #[must_use]
    pub fn step_failed(
        workflow: impl Into<String>,
        run: u32,
        step: impl Into<String>,
        entry: Option<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self::StepFailed {
            workflow: workflow.into(),
            run,
            step: step.into(),
            entry,
            reason: reason.into(),
        }
    }

    #[must_use]
    pub fn question(
        workflow: impl Into<String>,
        run: u32,
        step: impl Into<String>,
        question: impl Into<String>,
    ) -> Self {
        Self::Question {
            workflow: workflow.into(),
            run,
            step: step.into(),
            question: question.into(),
        }
    }

    /// The owner's `choice` for a question, with the `comment` that they gave beside it, which
    /// can be empty.
    #[must_use]
    pub fn answered(
        workflow: impl Into<String>,
        run: u32,
        step: impl Into<String>,
        question: impl Into<String>,
        choice: &str,
        comment: &str,
    ) -> Self {
        Self::Answered {
            workflow: workflow.into(),
            run,
            step: step.into(),
            question: question.into(),
            answer: match comment.is_empty() {
                true => choice.to_owned(),
                false => format!("{choice}: {comment}"),
            },
        }
    }

    /// Whether this is the answer to the question `asked`, so that both are one line.
    #[must_use]
    pub fn answers(&self, asked: &Self) -> bool {
        match (self, asked) {
            (
                Self::Answered { run, step, .. },
                Self::Question {
                    run: other,
                    step: of,
                    ..
                },
            ) => run == other && step == of,
            _ => false,
        }
    }

    #[must_use]
    pub fn paused(
        workflow: impl Into<String>,
        run: u32,
        state: WorkflowState,
        reason: impl Into<String>,
    ) -> Self {
        Self::Paused {
            workflow: workflow.into(),
            run,
            state,
            reason: reason.into(),
        }
    }

    #[must_use]
    pub fn resumed(workflow: impl Into<String>, run: u32, by_owner: bool) -> Self {
        Self::Resumed {
            workflow: workflow.into(),
            run,
            by_owner,
        }
    }

    #[must_use]
    pub fn changed(workflow: impl Into<String>, run: u32, what: Vec<String>) -> Self {
        Self::Changed {
            workflow: workflow.into(),
            run,
            what,
        }
    }

    #[must_use]
    pub fn repaired(
        workflow: impl Into<String>,
        run: u32,
        step: impl Into<String>,
        how: WorkflowRepair,
    ) -> Self {
        Self::Repaired {
            workflow: workflow.into(),
            run,
            step: step.into(),
            how,
        }
    }

    /// The end of a run that took `ms`. What else is known of it is set on the value.
    #[must_use]
    pub fn ended(workflow: impl Into<String>, run: u32, state: WorkflowState, ms: u64) -> Self {
        Self::Ended {
            workflow: workflow.into(),
            run,
            state,
            reason: None,
            ms,
            cost_micros: None,
            by_owner: false,
        }
    }

    /// Read one from a `plugin.event`. `None` for any other, and for one that this build does
    /// not know.
    #[must_use]
    pub fn read(plugin: &str, kind: &str, data: &Value) -> Option<Self> {
        let kind = kind.strip_prefix(KIND).filter(|_| plugin == PLUGIN)?;
        let mut data = data.as_object()?.clone();
        data.insert("kind".to_owned(), kind.into());
        serde_json::from_value(Value::Object(data)).ok()
    }

    /// The kind and the data of its `plugin.event`.
    #[must_use]
    pub fn event(&self) -> (String, Value) {
        let mut data = serde_json::to_value(self).unwrap_or_default();
        let kind = data.as_object_mut().and_then(|data| data.remove("kind"));
        let kind = kind.as_ref().and_then(Value::as_str).unwrap_or_default();
        (format!("{KIND}{kind}"), data)
    }

    /// The line that says it, in parts.
    #[must_use]
    #[cfg(feature = "plugin")]
    pub fn line(&self) -> Vec<(WorkflowInk, String)> {
        use WorkflowInk::{Dim, Name, Plain, Wrong};
        let plain = |text: &str| (Plain, text.to_owned());
        let name = |name: &str| (Name, workflow_title(name));
        let called = |before: &str, step: &str, after: &str| {
            let (step, number) = workflow_step(step);
            match number {
                Some(number) => vec![
                    plain(&format!("{before}{step} ")),
                    (Dim, "#".to_owned()),
                    plain(&format!("{number}{after}")),
                ],
                None => vec![plain(&format!("{before}{step}{after}"))],
            }
        };
        match self {
            Self::Asked { line, .. } => vec![plain(line)],
            Self::Checked {
                workflow, wrong, ..
            } => vec![
                name(workflow),
                plain(" workflow, before the start: "),
                (Wrong, sentence(wrong)),
            ],
            Self::Started {
                workflow, steps, ..
            } => vec![
                plain("Started "),
                name(workflow),
                plain(&format!(" workflow: {}", steps.join(", "))),
            ],
            Self::StepFailed {
                workflow,
                step,
                entry,
                reason,
                ..
            } => {
                let entry = entry.as_ref().map(|entry| format!(" for {entry}"));
                let entry = entry.unwrap_or_default();
                let mut line = vec![name(workflow)];
                line.extend(called(" workflow: ", step, &format!(" failed{entry}. ")));
                line.push((Wrong, sentence(reason)));
                line
            }
            Self::Question {
                workflow, question, ..
            }
            | Self::Answered {
                workflow, question, ..
            } => {
                let words = question.split_whitespace().collect::<Vec<_>>().join(" ");
                vec![name(workflow), plain(&format!(" workflow asks: {words}"))]
            }
            Self::Paused {
                workflow,
                state,
                reason,
                ..
            } => {
                let how = match state {
                    WorkflowState::Limited => " workflow stopped at a limit. ",
                    _ => " workflow was interrupted. ",
                };
                vec![name(workflow), plain(how), (Wrong, sentence(reason))]
            }
            Self::Resumed {
                workflow, by_owner, ..
            } => match by_owner {
                true => vec![
                    plain("You resumed the "),
                    name(workflow),
                    plain(" workflow"),
                ],
                false => vec![name(workflow), plain(" workflow goes on")],
            },
            Self::Changed { workflow, what, .. } => vec![
                name(workflow),
                plain(&format!(" workflow changed: {}", what.join(", "))),
            ],
            Self::Repaired {
                workflow,
                step,
                how,
                ..
            } => {
                let mut line = match how {
                    WorkflowRepair::Redo => called("You ran ", step, " again in the "),
                    WorkflowRepair::Skip => called("You skipped ", step, " in the "),
                };
                line.extend([name(workflow), plain(" workflow")]);
                line
            }
            Self::Ended {
                workflow,
                state,
                reason,
                ms,
                cost_micros,
                by_owner,
                ..
            } => {
                let took = time_taken(Duration::from_millis(*ms));
                // Exact enough for a sum that a person reads.
                #[allow(clippy::cast_precision_loss)]
                let cost = cost_micros
                    .filter(|cost| *cost > 0)
                    .map(|cost| format!(", {}", crate::format_usd(cost as f64 / 1e6)))
                    .unwrap_or_default();
                let how = match state {
                    WorkflowState::Finished => format!(" workflow finished in {took}{cost}"),
                    WorkflowState::Failed => format!(" workflow failed after {took}{cost}"),
                    _ => {
                        let who = if *by_owner { "you" } else { "Servo" };
                        format!(" workflow stopped by {who} after {took}{cost}")
                    }
                };
                let mut line = vec![name(workflow), plain(&how)];
                if let Some(reason) = reason.as_ref().filter(|_| *state == WorkflowState::Failed) {
                    line.extend([plain(". "), (Wrong, sentence(reason))]);
                }
                line
            }
        }
    }

    /// The remarks that belong to the line, which stand below it.
    #[must_use]
    pub fn below(&self) -> Vec<&str> {
        match self {
            Self::Checked { answer, .. } | Self::Answered { answer, .. } => vec![answer],
            Self::Started { .. } => WORKFLOW_STARTED.to_vec(),
            Self::Paused { .. } => vec!["/workflows resume goes on from there."],
            _ => Vec::new(),
        }
    }

    /// What a surface knows of the line besides its text.
    #[cfg(feature = "plugin")]
    #[must_use]
    pub fn note(&self) -> WorkflowNote {
        let (workflow, run) = match self {
            Self::Asked { workflow, .. } | Self::Checked { workflow, .. } => (workflow, None),
            Self::Started { workflow, run, .. }
            | Self::StepFailed { workflow, run, .. }
            | Self::Question { workflow, run, .. }
            | Self::Answered { workflow, run, .. }
            | Self::Paused { workflow, run, .. }
            | Self::Resumed { workflow, run, .. }
            | Self::Changed { workflow, run, .. }
            | Self::Repaired { workflow, run, .. }
            | Self::Ended { workflow, run, .. } => (workflow, Some(*run)),
        };
        let mut note = WorkflowNote::new(workflow_title(workflow), run);
        note.is_start = matches!(self, Self::Started { .. });
        note.is_wrong = matches!(
            self,
            Self::StepFailed { .. }
                | Self::Paused { .. }
                | Self::Ended {
                    state: WorkflowState::Failed,
                    ..
                }
        );
        note
    }

    /// The same as one text.
    #[must_use]
    #[cfg(feature = "plugin")]
    pub fn text(&self) -> String {
        let line: String = self.line().into_iter().map(|(_, text)| text).collect();
        match self {
            Self::Answered { answer, .. } => format!("{line}\n{answer}"),
            _ => line,
        }
    }
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(|first| first.to_uppercase().to_string());
    format!("{}{}", first.unwrap_or_default(), chars.as_str())
}

#[cfg(feature = "plugin")]
/// `text` with a capital at its start, unless that is something to be typed as it is, such as
/// the name of a setting.
fn sentence(text: &str) -> String {
    let first = text.split_whitespace().next().unwrap_or_default();
    let first = first.trim_end_matches(|end: char| end.is_ascii_punctuation());
    if first.contains(['.', '_', '/', '`', '=']) {
        return text.to_owned();
    }
    capital(text)
}

/// The name and the number of a step, from what it is called in a command: `Test#2`. A
/// person reads that as `Test #2`, with a dim `#`.
#[must_use]
pub fn workflow_step(step: &str) -> (&str, Option<&str>) {
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|it| it.is_ascii_digit());
    match step.rsplit_once('#') {
        Some((name, number)) if is_number(number) => (name, Some(number)),
        _ => (step, None),
    }
}

/// A workflow that would begin, in the parts that a surface lays out for its owner.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WorkflowStart {
    /// Its name, as its file has it.
    pub workflow: String,
    pub description: String,
    /// What the owner has to know before a yes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<WorkflowGiven>,
    /// Its steps, a line each, with those of a group below it and two spaces further in.
    pub steps: Vec<String>,
    /// The same steps as a Mermaid flowchart.
    pub diagram: String,
    /// What it may use, as a sentence without its full stop.
    pub limits: String,
    /// When the session looks in on it, when it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updates: Option<String>,
}

/// An input of a [`WorkflowStart`].
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WorkflowGiven {
    pub name: String,
    pub value: String,
    /// Whether the value names files, each as `@path`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_file: bool,
}

impl WorkflowGiven {
    #[must_use]
    pub fn new(name: impl Into<String>, value: impl Into<String>, is_file: bool) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            is_file,
        }
    }
}

impl WorkflowStart {
    #[must_use]
    pub fn new(workflow: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            workflow: workflow.into(),
            description: description.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_warning => warning: Option<String>,
        with_inputs => inputs: Vec<WorkflowGiven>,
        with_steps => steps: Vec<String>,
        with_diagram => diagram: String,
        with_limits => limits: String,
        with_updates => updates: Option<String>,
    );

    /// What the owner is asked.
    #[must_use]
    pub fn question(&self) -> String {
        format!("Start {} workflow?", workflow_title(&self.workflow))
    }

    /// The parts as lines, for a surface that lays nothing out.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![self.description.clone()];
        lines.extend(self.warning.clone());
        let given = |given: &WorkflowGiven| format!("{} = {}", given.name, given.value);
        lines.extend(self.inputs.iter().map(given));
        lines.push(String::new());
        lines.extend(self.steps.iter().cloned());
        lines.push(self.limits.clone());
        lines.extend(self.updates.clone());
        lines
    }

    /// Every text in it, to change it in place.
    pub fn texts(&mut self) -> impl Iterator<Item = &mut String> {
        let inputs = self.inputs.iter_mut();
        [
            &mut self.workflow,
            &mut self.description,
            &mut self.diagram,
            &mut self.limits,
        ]
        .into_iter()
        .chain(&mut self.warning)
        .chain(inputs.flat_map(|given| [&mut given.name, &mut given.value]))
        .chain(&mut self.steps)
        .chain(&mut self.updates)
    }
}

/// The name of a workflow as a person reads it: `review-change` is Review Change.
#[must_use]
pub fn workflow_title(name: &str) -> String {
    let words = name.split('-').filter(|word| !word.is_empty());
    words.map(capital).collect::<Vec<_>>().join(" ")
}

/// A duration in at most two units: `2h 5m`, `14m`, `3s`.
#[must_use]
pub fn time_taken(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    match (hours, minutes, seconds % 60) {
        (0, 0, seconds) => format!("{seconds}s"),
        (0, minutes, 0) => format!("{minutes}m"),
        (0, minutes, seconds) if minutes < 10 => format!("{minutes}m {seconds}s"),
        (0, minutes, _) => format!("{minutes}m"),
        (hours, 0, _) => format!("{hours}h"),
        (hours, minutes, _) => format!("{hours}h {minutes}m"),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn news_come_back_from_the_log_and_say_what_happened() {
        let mut ended = WorkflowNews::ended("review-change", 2, WorkflowState::Failed, 142_000);
        if let WorkflowNews::Ended {
            reason,
            cost_micros,
            ..
        } = &mut ended
        {
            *reason = Some("it has reached its limit".to_owned());
            *cost_micros = Some(880_000);
        }
        let mut by_model = WorkflowNews::ended("convert", 1, WorkflowState::Stopped, 3_000);
        if let WorkflowNews::Ended { reason, .. } = &mut by_model {
            *reason = Some("it was stopped".to_owned());
        }
        let mut stopped = WorkflowNews::ended("convert", 1, WorkflowState::Stopped, 3_000);
        if let WorkflowNews::Ended { by_owner, .. } = &mut stopped {
            *by_owner = true;
        }
        let steps = vec!["Find".to_owned(), "Merge".to_owned()];
        let file = Some("src/cart.js".to_owned());
        for (news, says) in [
            (
                WorkflowNews::started("convert", 1, steps).with_diagram("flowchart LR"),
                "Started Convert workflow: Find, Merge",
            ),
            (
                WorkflowNews::checked("convert", "line 3: no such agent", "Run anyway"),
                "Convert workflow, before the start: Line 3: no such agent",
            ),
            (
                WorkflowNews::step_failed("convert", 1, "Test", file, "it exited with code 1"),
                "Convert workflow: Test failed for src/cart.js. It exited with code 1",
            ),
            (
                WorkflowNews::question("convert", 1, "Approve", "Merge the\nfiles?"),
                "Convert workflow asks: Merge the files?",
            ),
            (
                WorkflowNews::answered("convert", 1, "Approve", "Merge?", "go ahead", "squash"),
                "Convert workflow asks: Merge?\ngo ahead: squash",
            ),
            (
                WorkflowNews::paused(
                    "convert",
                    1,
                    WorkflowState::Limited,
                    "it has reached its limit of 2h",
                ),
                "Convert workflow stopped at a limit. It has reached its limit of 2h",
            ),
            (
                WorkflowNews::paused("convert", 1, WorkflowState::Interrupted, "Servo exited"),
                "Convert workflow was interrupted. Servo exited",
            ),
            (
                WorkflowNews::changed("convert", 1, vec!["Test".into(), "Report (new)".into()]),
                "Convert workflow changed: Test, Report (new)",
            ),
            (
                WorkflowNews::resumed("convert", 1, true),
                "You resumed the Convert workflow",
            ),
            (
                WorkflowNews::resumed("convert", 1, false),
                "Convert workflow goes on",
            ),
            (
                WorkflowNews::repaired("convert", 1, "Test", WorkflowRepair::Redo),
                "You ran Test again in the Convert workflow",
            ),
            (
                ended,
                "Review Change workflow failed after 2m 22s, $0.8800. It has reached its limit",
            ),
            (stopped, "Convert workflow stopped by you after 3s"),
            (by_model, "Convert workflow stopped by Servo after 3s"),
            (
                WorkflowNews::ended("convert", 1, WorkflowState::Finished, 60_000),
                "Convert workflow finished in 1m",
            ),
        ] {
            assert_eq!(news.text(), says);
            let (kind, data) = news.event();
            assert!(data.get("kind").is_none() && kind.starts_with("workflow."));
            assert_eq!(WorkflowNews::read("workflows", &kind, &data), Some(news));
            assert_eq!(WorkflowNews::read("other", &kind, &data), None);
        }
        let later = json!({"workflow": "a", "run": 1});
        assert_eq!(
            WorkflowNews::read("workflows", "workflow.moved", &later),
            None
        );
    }

    #[test]
    fn an_answer_belongs_to_the_question_of_its_step() {
        let answer = |comment| WorkflowNews::answered("a", 1, "Approve", "Go on?", "yes", comment);
        assert_eq!(answer("").below(), ["yes"]);
        for (run, step, belongs) in [
            (1, "Approve", true),
            (2, "Approve", false),
            (1, "Ask", false),
        ] {
            let asked = WorkflowNews::question("a", run, step, "Go on?");
            assert_eq!(answer("").answers(&asked), belongs);
        }
        assert!(!answer("").answers(&answer("")));
    }

    #[test]
    fn a_state_that_waits_for_someone_neither_goes_on_nor_is_over() {
        for state in [
            WorkflowState::Blocked,
            WorkflowState::Interrupted,
            WorkflowState::Limited,
        ] {
            assert!(!state.is_live() && !state.is_over(), "{state}");
        }
        assert!(WorkflowState::Preparing.is_live() && !WorkflowState::Preparing.is_over());
        assert!(WorkflowState::Stopped.is_over() && !WorkflowState::Stopped.is_live());
    }

    #[test]
    fn the_wire_spells_a_state_as_a_listing_does() {
        for state in [
            WorkflowState::Preparing,
            WorkflowState::Running,
            WorkflowState::Blocked,
            WorkflowState::Interrupted,
            WorkflowState::Limited,
            WorkflowState::Finished,
            WorkflowState::Failed,
            WorkflowState::Stopped,
        ] {
            assert_eq!(serde_json::json!(state), state.as_str());
        }
    }
}
