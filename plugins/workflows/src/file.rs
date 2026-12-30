//! `WORKFLOW.md`: front matter that says what a run is given, and a heading for each step.
//!
//! Everything wrong with a file is found in one reading, so that nobody corrects one mistake
//! at a time.

use std::time::Duration;

use serde_json::{Map, Value as Json};
use servo_agent_sdk::{ReasoningEffort, SpendLimits};

use crate::condition::Condition;
use crate::template::Template;
use crate::value::{Field, Type, Value, named};
use crate::words::{HEADING_MAX, is_heading, is_name, listed, nearest};

/// The longest name of a workflow, which is typed after a `/`.
const NAME_MAX: usize = 32;

/// The settings that a heading can have, and those that only a later version reads.
const SETTINGS: [&str; 19] = [
    "ask",
    "agent",
    "model",
    "effort",
    "skills",
    "read only",
    "keep agent",
    "worktree",
    "outputs",
    "run",
    "steps",
    "for each",
    "repeat",
    "at once",
    "if",
    "keep if",
    "stop when",
    "retry",
    "time limit",
];
const LATER: [&str; 4] = ["workflow", "with", "next", "inputs"];
const FIELDS: [&str; 6] = [
    "name",
    "description",
    "inputs",
    "uses",
    "limits",
    "progress",
];
const LATER_FIELDS: [&str; 1] = ["setup"];

/// Something wrong with a file.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Problem {
    /// The line in the file, from 1.
    pub line: u32,
    /// The heading of the step it is about, if it is about one.
    pub step: Option<String>,
    /// What is wrong.
    pub text: String,
}

/// A workflow as its file has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Workflow {
    /// What it is started by, which is also the name of its folder.
    pub name: String,
    /// What it does.
    pub description: String,
    /// What a run is given.
    pub inputs: Vec<Input>,
    /// Agent definitions from outside the folder.
    pub agents: Vec<String>,
    /// Skills from outside the folder.
    pub skills: Vec<String>,
    /// What a run may use.
    pub limits: Limits,
    /// After how many steps the coordinator looks in on a run that goes well.
    pub progress: Option<u32>,
    /// The steps at the top, in order.
    pub steps: Vec<Step>,
}

/// Something that a run is given.
#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    /// Its name and type.
    pub field: Field,
    /// What it is.
    pub about: String,
    /// Whether it can be left out.
    pub optional: bool,
    /// The value when it is left out.
    pub default: Option<Value>,
    /// The line it is on.
    pub line: u32,
}

/// What a run may use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    /// Money, tokens, and requests.
    pub spend: SpendLimits,
    /// How long it may work.
    pub time: Option<Duration>,
}

/// One heading, with what is below it.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// The heading.
    pub name: String,
    /// The line it is on.
    pub line: u32,
    /// What it does.
    pub kind: Kind,
    /// What it hands back, by name.
    pub outputs: Vec<Field>,
    /// The entries that it runs for.
    pub each: Option<Each>,
    /// How often it runs.
    pub repeat: Option<Repeat>,
    /// How many entries run together.
    pub at_once: Option<Count>,
    /// Skip it unless this holds.
    pub when: Option<Condition>,
    /// Which entries can be seen from outside.
    pub keep_if: Option<Condition>,
    /// End it early once this holds.
    pub stop_when: Option<Condition>,
    /// What happens after a failure.
    pub retry: Option<Retry>,
    /// How long it may take.
    pub time_limit: Option<Duration>,
    /// Whether it works in a git worktree, which the steps of a group share.
    pub worktree: bool,
}

/// What a step does.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// An agent works on a task.
    Agent {
        /// The task, with names in it.
        task: String,
        /// The line that the task begins on.
        task_line: u32,
        /// The definition it is started from.
        agent: Option<String>,
        /// The model, as the file writes it.
        model: Option<String>,
        /// How hard the model thinks.
        effort: Option<ReasoningEffort>,
        /// What it has read when it starts.
        skills: Vec<String>,
        /// Whether it can only read.
        read_only: bool,
        /// Whether one agent does every round of the loop that it is in.
        keep: bool,
    },
    /// A command runs.
    Command {
        /// The command line, with names in it.
        line: String,
    },
    /// The owner is asked something.
    Ask {
        /// The question, with names in it.
        question: String,
        /// The line that the question begins on.
        question_line: u32,
        /// What they can choose.
        choices: Vec<String>,
    },
    /// The steps below it run.
    Group {
        /// Whether they start together.
        parallel: Parallel,
        /// The steps.
        steps: Vec<Step>,
    },
}

/// Whether the steps of a group start together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parallel {
    /// They do.
    Yes,
    /// One starts when the one before it has ended.
    No,
}

/// The entries of a `for each`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Each {
    /// What an entry is called.
    pub entry: String,
    /// Where they come from.
    pub from: Entries,
}

/// Where entries come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entries {
    /// A list that an input has.
    Input(String),
    /// A list that a step gave.
    Result(crate::condition::Reference),
    /// A list written out in the file.
    Written(Vec<String>),
}

/// How often a step runs.
#[derive(Clone, Debug, PartialEq)]
pub enum Repeat {
    /// This often.
    Times {
        /// How often.
        count: Count,
        /// Whether all of them start together.
        parallel: Parallel,
    },
    /// Until a condition holds.
    Until {
        /// The most rounds.
        most: Count,
        /// What ends it.
        until: Condition,
        /// In how many rounds, one after the other, it has to hold.
        in_a_row: u32,
    },
}

/// A whole number from 1, or the input that gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Count {
    /// Written in the file.
    Fixed(u32),
    /// An input of the type `number`.
    Input(String),
}

/// What happens after a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retry {
    /// How often it runs again.
    pub times: u32,
    /// What then happens.
    pub then: Then,
}

/// What happens when a step has failed for the last time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Then {
    /// What needs it waits until somebody repairs it.
    Wait,
    /// The run ends as failed.
    Stop,
    /// The run goes on without it.
    Skip,
}

/// Read the text of a `WORKFLOW.md`.
///
/// # Errors
///
/// Everything that is wrong with it, in the order of the file.
pub fn parse(text: &str) -> Result<Workflow, Vec<Problem>> {
    let mut reader = Reader::default();
    let workflow = reader.workflow(text);
    reader.problems.sort();
    match workflow {
        Some(workflow) if reader.problems.is_empty() => Ok(workflow),
        _ => Err(reader.problems),
    }
}

/// A heading with the lines below it, before anything in them is read.
struct Section<'a> {
    level: usize,
    name: &'a str,
    line: u32,
    /// Each line below it with its number.
    below: Vec<(u32, &'a str)>,
}

/// The settings of a heading as they are written, and the text after them.
struct Written<'a> {
    settings: Vec<(u32, &'a str, &'a str)>,
    text: String,
    text_line: u32,
}

#[derive(Default)]
struct Reader {
    problems: Vec<Problem>,
}

impl Reader {
    fn wrong(&mut self, line: u32, step: Option<&str>, text: impl Into<String>) {
        self.problems.push(Problem {
            line,
            step: step.map(str::to_owned),
            text: text.into(),
        });
    }

    fn workflow(&mut self, text: &str) -> Option<Workflow> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let lines: Vec<&str> = text.lines().collect();
        if lines.first().is_none_or(|line| line.trim_end() != "---") {
            self.wrong(
                1,
                None,
                "the file has to begin with `---` and its name and description",
            );
            return None;
        }
        let Some(end) = lines[1..].iter().position(|line| line.trim_end() == "---") else {
            self.wrong(1, None, "the part between `---` lines is not closed");
            return None;
        };
        let front = self.front(&lines[1..=end])?;
        let steps = self.steps(&lines, end + 2);
        if steps.is_empty() && self.problems.is_empty() {
            self.wrong(
                number(end + 1),
                None,
                "there is no step; a heading such as `# Plan` is one",
            );
        }
        Some(Workflow { steps, ..front })
    }

    // The part between the `---` lines.

    fn front(&mut self, lines: &[&str]) -> Option<Workflow> {
        let front = match serde_saphyr::from_str::<Json>(&lines.join("\n")) {
            Ok(Json::Object(front)) => front,
            Ok(_) => Map::new(),
            Err(error) => {
                let said = error.to_string();
                let said = said.lines().next().unwrap_or_default();
                let text = format!(
                    "the part between `---` lines is not valid YAML: {said}; a text with `: ` in it needs quotes"
                );
                self.wrong(1, None, text);
                return None;
            }
        };
        let at = |key: &str| {
            let begins = |line: &&str| line.trim_start().starts_with(key);
            lines.iter().position(begins).map_or(1, |at| number(at + 1))
        };
        for key in front.keys() {
            if LATER_FIELDS.contains(&key.as_str()) {
                self.wrong(
                    at(key),
                    None,
                    format!("`{key}` does not work in this version"),
                );
            } else if !FIELDS.contains(&key.as_str()) {
                self.wrong(at(key), None, unknown("field", key, &FIELDS));
            }
        }
        let name = self.required(&front, "name", at("name"));
        if !name.is_empty() && !is_workflow_name(&name) {
            let text = format!(
                "the name `{name}` has to be a lowercase letter, then lowercase letters, digits, \
                 and `-`, up to {NAME_MAX}"
            );
            self.wrong(at("name"), None, text);
        }
        let description = self.required(&front, "description", at("description"));
        let mut inputs: Vec<Input> = Vec::new();
        match front.get("inputs") {
            None | Some(Json::Null) => {}
            Some(Json::Object(given)) => {
                for (key, about) in given {
                    let line = at(key);
                    match input(key, plain(about).as_deref(), line) {
                        Ok(input) if inputs.iter().any(|i| i.field.name == input.field.name) => {
                            let text = format!("the input `{}` is there twice", input.field.name);
                            self.wrong(line, None, text);
                        }
                        Ok(input) => inputs.push(input),
                        Err(why) => self.wrong(line, None, format!("the input `{key}`: {why}")),
                    }
                }
            }
            Some(_) => self.wrong(
                at("inputs"),
                None,
                "`inputs` needs one line for each, as in `topic (text): What it is about`",
            ),
        }
        let (agents, skills) = self.uses(front.get("uses"), at("uses"));
        let limits = self.limits(front.get("limits"), at("limits"));
        let progress = front.get("progress").and_then(|given| {
            let read = plain(given).and_then(|given| step_count(&given));
            if read.is_none() {
                let text = "`progress` needs a number of steps, as in `10 steps`";
                self.wrong(at("progress"), None, text);
            }
            read
        });
        Some(Workflow {
            name,
            description,
            inputs,
            agents,
            skills,
            limits,
            progress,
            steps: Vec::new(),
        })
    }

    fn required(&mut self, front: &Map<String, Json>, key: &str, line: u32) -> String {
        let text = front.get(key).and_then(plain).unwrap_or_default();
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            self.wrong(line, None, format!("`{key}` is missing"));
        }
        text
    }

    fn uses(&mut self, uses: Option<&Json>, line: u32) -> (Vec<String>, Vec<String>) {
        let (mut agents, mut skills) = (Vec::new(), Vec::new());
        let uses = match uses {
            None | Some(Json::Null) => return (agents, skills),
            Some(Json::Object(uses)) => uses,
            Some(_) => {
                self.wrong(
                    line,
                    None,
                    "`uses` needs `agents` or `skills` with a list of names",
                );
                return (agents, skills);
            }
        };
        for (key, names) in uses {
            let into = match key.as_str() {
                "agents" => &mut agents,
                "skills" => &mut skills,
                "workflows" => {
                    self.wrong(
                        line,
                        None,
                        "`uses: workflows` does not work in this version",
                    );
                    continue;
                }
                _ => {
                    self.wrong(
                        line,
                        None,
                        unknown("part of `uses`", key, &["agents", "skills"]),
                    );
                    continue;
                }
            };
            let read = names
                .as_array()
                .map(|names| names.iter().map(plain).collect());
            match read {
                Some(Some(names)) => *into = names,
                _ => self.wrong(
                    line,
                    None,
                    format!("`{key}` needs a list, as in `[reviewer]`"),
                ),
            }
        }
        (agents, skills)
    }

    fn limits(&mut self, given: Option<&Json>, line: u32) -> Limits {
        let mut limits = Limits::default();
        let given = match given {
            None | Some(Json::Null) => return limits,
            Some(Json::Object(given)) => given,
            Some(_) => {
                self.wrong(
                    line,
                    None,
                    "`limits` needs values by name, as in `{ cost: 10 }`",
                );
                return limits;
            }
        };
        for (key, value) in given {
            let whole = || value.as_u64().filter(|count| *count > 0);
            let read = match key.as_str() {
                "cost" => {
                    let micros = value.as_f64().and_then(SpendLimits::micros_from_usd);
                    limits.spend.cost_micros = micros;
                    micros.is_some()
                }
                "tokens" => {
                    limits.spend.tokens = whole();
                    whole().is_some()
                }
                "requests" => {
                    limits.spend.requests = whole();
                    whole().is_some()
                }
                "time" => {
                    limits.time = plain(value).and_then(|text| duration(&text));
                    limits.time.is_some()
                }
                _ => {
                    let known = ["cost", "tokens", "requests", "time"];
                    self.wrong(line, None, unknown("limit", key, &known));
                    continue;
                }
            };
            if !read {
                let example = if key == "time" {
                    "`8 hours`"
                } else {
                    "a number above 0"
                };
                self.wrong(line, None, format!("the limit `{key}` needs {example}"));
            }
        }
        limits
    }

    // The headings.

    fn steps(&mut self, lines: &[&str], from: usize) -> Vec<Step> {
        let mut sections: Vec<Section<'_>> = Vec::new();
        let mut fence: Option<&str> = None;
        for (at, line) in lines.iter().enumerate().skip(from) {
            let marks = line.trim_start();
            if let Some(open) = fence {
                if marks.starts_with(open) && marks.trim_end().chars().all(|c| open.contains(c)) {
                    fence = None;
                }
            } else if let Some(open) = opened(marks) {
                fence = Some(open);
            } else if let Some((level, name)) = heading(line) {
                sections.push(Section {
                    level,
                    name,
                    line: number(at),
                    below: Vec::new(),
                });
                continue;
            }
            match sections.last_mut() {
                Some(section) => section.below.push((number(at), line)),
                None if line.trim().is_empty() => {}
                None => self.wrong(
                    number(at),
                    None,
                    "no agent is told this text, because it stands before the first heading",
                ),
            }
        }
        for (at, section) in sections.iter().enumerate() {
            let Section { name, line, .. } = *section;
            if !is_heading(name) {
                let text = format!(
                    "the heading `{name}` has to be letters, digits, spaces, and `-`, up to {HEADING_MAX}"
                );
                self.wrong(line, None, text);
            }
            let same = |other: &&Section<'_>| other.name.to_lowercase() == name.to_lowercase();
            if let Some(first) = sections[..at].iter().find(same) {
                let text = format!(
                    "the heading `{name}` is already used on line {}",
                    first.line
                );
                self.wrong(line, None, text);
            }
            let above = at.checked_sub(1).map_or(0, |above| sections[above].level);
            if section.level > above + 1 {
                let text = format!("`{name}` needs a heading one level above it");
                self.wrong(line, Some(name), text);
            }
        }
        self.nested(&sections)
    }

    /// The steps of `sections`, whose first one has the level that they stand at.
    fn nested(&mut self, sections: &[Section<'_>]) -> Vec<Step> {
        let mut steps = Vec::new();
        let mut rest = sections;
        while let Some((first, after)) = rest.split_first() {
            let end = after.iter().position(|below| below.level <= first.level);
            let (below, next) = after.split_at(end.unwrap_or(after.len()));
            let inside = self.nested(below);
            steps.push(self.step(first, inside));
            rest = next;
        }
        steps
    }

    fn step(&mut self, section: &Section<'_>, inside: Vec<Step>) -> Step {
        let name = section.name;
        let written = self.written(section);
        let mut found = Found::default();
        for (line, key, value) in &written.settings {
            if let Err(why) = found.read(key, value) {
                self.wrong(*line, Some(name), why);
            }
        }
        let line_of = |key: &str| {
            let found = written.settings.iter().find(|(_, name, _)| *name == key);
            found.map_or(section.line, |(line, ..)| *line)
        };
        let has = |key: &&&str| written.settings.iter().any(|(_, name, _)| *name == **key);
        let has_text = !written.text.is_empty();
        let group = !inside.is_empty();
        let command = found.run.is_some();
        let ask = found.ask.is_some();

        let refused: &[&str] = match (group, command || ask) {
            (true, _) => &[
                "ask",
                "agent",
                "model",
                "effort",
                "skills",
                "read only",
                "keep agent",
                "outputs",
                "run",
                "time limit",
            ],
            (false, true) if ask => &[
                "run",
                "agent",
                "model",
                "effort",
                "skills",
                "read only",
                "keep agent",
                "worktree",
                "outputs",
                "steps",
                "for each",
                "repeat",
                "at once",
                "keep if",
                "stop when",
                "retry",
                "time limit",
            ],
            (false, true) => &[
                "agent",
                "model",
                "effort",
                "skills",
                "read only",
                "keep agent",
                "worktree",
                "steps",
            ],
            (false, false) => &["steps"],
        };
        let what = match (group, command, ask) {
            (true, ..) => "a step with headings below it",
            (false, _, true) => "a question to the user",
            (false, true, false) => "a command",
            (false, false, false) => "a step without headings below it",
        };
        for key in refused.iter().filter(has) {
            self.wrong(
                line_of(key),
                Some(name),
                format!("{what} cannot have `{key}`"),
            );
        }
        if has_text && (group || (command && !ask)) {
            let text = format!("no agent is told this text, because `{name}` is {what}");
            self.wrong(written.text_line, Some(name), text);
        }
        if !has_text && !group && ask {
            let text = "this step has no text below its settings, which is what the user is asked";
            self.wrong(section.line, Some(name), text);
        }
        if !has_text && !group && !command && !ask {
            let text = "this step has no text that says what to do, and no `run`";
            self.wrong(section.line, Some(name), text);
        }
        if !group && matches!(found.repeat, Some(Repeat::Until { .. })) {
            let text = "only a step with headings below it can repeat until something holds";
            self.wrong(line_of("repeat"), Some(name), text);
        }
        if found.each.is_some() && found.repeat.is_some() {
            let text =
                "a step can have `for each` or `repeat`; put one of them on a group around it";
            self.wrong(line_of("repeat"), Some(name), text);
        }
        if found.worktree && found.read_only {
            let text = "a step that is `read only` changes nothing, so it needs no `worktree`";
            self.wrong(line_of("worktree"), Some(name), text);
        }
        let many = found.each.is_some()
            || matches!(
                &found.repeat,
                Some(Repeat::Times {
                    parallel: Parallel::Yes,
                    ..
                })
            );
        for key in ["at once", "keep if"]
            .iter()
            .filter(|key| has(key) && !many)
        {
            let text = format!("`{key}` needs `for each` or `repeat: 3 times, in parallel`");
            self.wrong(line_of(key), Some(name), text);
        }
        if found.stop_when.is_some() && !many && !(group && found.parallel) {
            let text = "`stop when` needs steps that run in parallel";
            self.wrong(line_of("stop when"), Some(name), text);
        }

        let kind = match (group, found.ask, found.run) {
            (true, ..) => Kind::Group {
                parallel: if found.parallel {
                    Parallel::Yes
                } else {
                    Parallel::No
                },
                steps: inside,
            },
            (false, Some(choices), _) => Kind::Ask {
                question: written.text,
                question_line: written.text_line,
                choices,
            },
            (false, None, Some(line)) => Kind::Command { line },
            (false, None, None) => Kind::Agent {
                task: written.text,
                task_line: written.text_line,
                agent: found.agent,
                model: found.model,
                effort: found.effort,
                skills: found.skills,
                read_only: found.read_only,
                keep: found.keep_agent,
            },
        };
        Step {
            name: name.to_owned(),
            line: section.line,
            kind,
            outputs: found.outputs,
            each: found.each,
            repeat: found.repeat,
            at_once: found.at_once,
            when: found.when,
            keep_if: found.keep_if,
            stop_when: found.stop_when,
            retry: found.retry,
            time_limit: found.time_limit,
            worktree: found.worktree,
        }
    }

    /// Part a heading's lines into its settings, which are the list right below it, and the
    /// text after them.
    fn written<'a>(&mut self, section: &Section<'a>) -> Written<'a> {
        let blank = |line: &&(u32, &str)| line.1.trim().is_empty();
        let start = section.below.iter().take_while(blank).count();
        let below = &section.below[start..];
        let count = below
            .iter()
            .take_while(|(_, line)| line.starts_with("- "))
            .count();
        let mut settings: Vec<(u32, &str, &str)> = Vec::new();
        for (line, text) in &below[..count] {
            let text = text[2..].trim();
            let (key, value) = text.split_once(':').unwrap_or((text, ""));
            let (key, value) = (key.trim(), value.trim());
            if settings.iter().any(|(_, before, _)| *before == key) {
                self.wrong(*line, Some(section.name), format!("`{key}` is there twice"));
            }
            settings.push((*line, key, value));
        }
        let after = &below[count..];
        let after = &after[after.iter().take_while(blank).count()..];
        let text = after
            .iter()
            .map(|(_, line)| *line)
            .collect::<Vec<_>>()
            .join("\n");
        Written {
            settings,
            text: text.trim_end().to_owned(),
            text_line: after.first().map_or(section.line, |(line, _)| *line),
        }
    }
}

/// The settings of one heading.
#[derive(Default)]
struct Found {
    ask: Option<Vec<String>>,
    agent: Option<String>,
    model: Option<String>,
    effort: Option<ReasoningEffort>,
    skills: Vec<String>,
    read_only: bool,
    keep_agent: bool,
    worktree: bool,
    outputs: Vec<Field>,
    run: Option<String>,
    parallel: bool,
    each: Option<Each>,
    repeat: Option<Repeat>,
    at_once: Option<Count>,
    when: Option<Condition>,
    keep_if: Option<Condition>,
    stop_when: Option<Condition>,
    retry: Option<Retry>,
    time_limit: Option<Duration>,
}

impl Found {
    fn read(&mut self, key: &str, value: &str) -> Result<(), String> {
        let about = |why: String| format!("`{key}`: {why}");
        let alone = match key {
            "read only" => Some(&mut self.read_only),
            "keep agent" => Some(&mut self.keep_agent),
            "worktree" => Some(&mut self.worktree),
            _ => None,
        };
        if let Some(alone) = alone {
            if !value.is_empty() {
                return Err(format!("`{key}` stands alone, without a value"));
            }
            *alone = true;
            return Ok(());
        }
        if SETTINGS.contains(&key) && value.is_empty() {
            return Err(format!("`{key}` needs a value"));
        }
        match key {
            // The rules are those of a fixed choice, and only the name differs.
            "ask" => match Type::read(&format!("one of {value}")) {
                Ok(Type::OneOf(choices)) => self.ask = Some(choices),
                Ok(_) => return Err(about("write it as `go ahead, change it`".to_owned())),
                Err(why) => return Err(why.replace("`one of`", "`ask`")),
            },
            "agent" => self.agent = Some(value.to_owned()),
            "model" => self.model = Some(value.to_owned()),
            "effort" => {
                let effort = ReasoningEffort::parse(value);
                self.effort = Some(effort.map_err(|error| about(error.message().to_owned()))?);
            }
            "skills" => {
                self.skills = value
                    .split(',')
                    .map(|name| name.trim().to_owned())
                    .collect();
                if self.skills.iter().any(String::is_empty) {
                    return Err(about("a name is missing between two commas".to_owned()));
                }
            }
            "outputs" => self.outputs = named(value).map_err(about)?,
            "run" => self.run = Some(value.to_owned()),
            "steps" if value == "in parallel" => self.parallel = true,
            "steps" => return Err(about("the only value is `in parallel`".to_owned())),
            "for each" => self.each = Some(each(value).map_err(about)?),
            "repeat" => self.repeat = Some(repeat(value).map_err(about)?),
            "at once" => self.at_once = Some(count(value).map_err(about)?),
            "if" => self.when = Some(Condition::read(value).map_err(about)?),
            "keep if" => self.keep_if = Some(Condition::read(value).map_err(about)?),
            "stop when" => self.stop_when = Some(Condition::read(value).map_err(about)?),
            "retry" => self.retry = Some(retry(value).map_err(about)?),
            "time limit" => {
                let read = duration(value);
                self.time_limit = Some(
                    read.ok_or_else(|| about("write it as `90s` or `10 minutes`".to_owned()))?,
                );
            }
            _ if LATER.contains(&key) => {
                return Err(format!("`{key}` does not work in this version"));
            }
            _ => {
                let hint = "; if this list is part of the task, put a line of text above it";
                return Err(unknown("setting", key, &SETTINGS) + hint);
            }
        }
        Ok(())
    }
}

/// `line` as a heading: its level and its words.
fn heading(line: &str) -> Option<(usize, &str)> {
    let words = line.trim_start_matches('#');
    let level = line.len() - words.len();
    let is_one = (1..=6).contains(&level) && words.starts_with(' ');
    is_one.then(|| (level, words.trim()))
}

/// The marks that open a code block, when `line` does.
fn opened(line: &str) -> Option<&str> {
    let mark = line.chars().next().filter(|mark| "`~".contains(*mark))?;
    let count = line.len() - line.trim_start_matches(mark).len();
    (count >= 3).then(|| &line[..count])
}

/// The number in `10 steps`, from 1.
pub(crate) fn step_count(text: &str) -> Option<u32> {
    let mut words = text.split_whitespace();
    let count: u32 = words.next()?.parse().ok()?;
    let is_right = matches!(words.next(), None | Some("step" | "steps")) && words.next().is_none();
    Some(count).filter(|count| is_right && *count > 0)
}

pub(crate) fn is_workflow_name(name: &str) -> bool {
    name.len() <= NAME_MAX
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// An input from its line: `score (number, default 8)`.
fn input(key: &str, about: Option<&str>, line: u32) -> Result<Input, String> {
    let (name, inside) = match key.split_once('(') {
        Some((name, rest)) => {
            let inside = rest.trim_end().strip_suffix(')');
            (name.trim(), inside.ok_or("a parenthesis has no partner")?)
        }
        None => (key.trim(), "text"),
    };
    if !is_name(name) {
        return Err("a name has lowercase letters, digits, and `_`".to_owned());
    }
    let mut parts = listed(inside).ok_or("a parenthesis has no partner")?;
    let last = parts.last().copied().unwrap_or_default();
    let written = last.strip_prefix("default ").map(str::trim);
    let optional = last == "optional";
    if optional || written.is_some() {
        parts.pop();
    }
    let ty = match parts.is_empty() {
        true => Type::Text,
        false => Type::read(&parts.join(", "))?,
    };
    let default = match written {
        Some(_) if ty.is_list() => return Err("a list cannot have a default".to_owned()),
        Some(value) => {
            let value = ty.value(&[value.to_owned()]);
            Some(value.map_err(|why| format!("the default {why}"))?)
        }
        None => None,
    };
    Ok(Input {
        field: Field {
            name: name.to_owned(),
            ty,
        },
        about: about.unwrap_or_default().trim().to_owned(),
        optional: optional || default.is_some(),
        default,
        line,
    })
}

fn each(value: &str) -> Result<Each, String> {
    let example = "write it as `file in Find.files` or `angle in security, speed`";
    let (entry, from) = value.split_once(" in ").ok_or(example)?;
    let (entry, from) = (entry.trim(), from.trim());
    if !is_name(entry) {
        return Err(format!(
            "`{entry}` cannot be a name; use lowercase letters, digits, and `_`"
        ));
    }
    let from = match from.split_once('.') {
        Some((step, result)) if is_heading(step) && is_name(result) => {
            Entries::Result(crate::condition::Reference {
                step: step.to_owned(),
                result: result.to_owned(),
            })
        }
        None if from.contains(',') => {
            let written: Vec<String> = from.split(',').map(|e| e.trim().to_owned()).collect();
            if written.iter().any(String::is_empty) {
                return Err("an entry is missing between two commas".to_owned());
            }
            Entries::Written(written)
        }
        None if is_name(from) => Entries::Input(from.to_owned()),
        _ => return Err(example.to_owned()),
    };
    Ok(Each {
        entry: entry.to_owned(),
        from,
    })
}

fn repeat(value: &str) -> Result<Repeat, String> {
    let example =
        "write it as `3 times`, `3 times, in parallel`, or `up to 5 times, until Judge.score >= 8`";
    if let Some(rest) = value.strip_prefix("up to ") {
        let (most, rest) = times(rest).ok_or(example)?;
        let until = rest.strip_prefix(',').map(str::trim);
        let until = until
            .and_then(|rest| rest.strip_prefix("until "))
            .ok_or(example)?;
        let (until, in_a_row) = match until.rsplit_once(',') {
            Some((until, row)) if row.trim().ends_with("in a row") => {
                let row = row.trim().trim_end_matches("in a row");
                match times(row.trim()) {
                    Some((Count::Fixed(row), "")) if row > 1 => (until, row),
                    _ => return Err("write it as `, 2 times in a row`".to_owned()),
                }
            }
            _ => (until, 1),
        };
        return Ok(Repeat::Until {
            most,
            until: Condition::read(until)?,
            in_a_row,
        });
    }
    let (count, rest) = times(value).ok_or(example)?;
    let parallel = match rest.trim_start_matches(',').trim() {
        "" => Parallel::No,
        "in parallel" => Parallel::Yes,
        _ => return Err(example.to_owned()),
    };
    Ok(Repeat::Times { count, parallel })
}

/// The count in front of `times`, and what follows that word.
fn times(text: &str) -> Option<(Count, &str)> {
    // The name of an input can have the word in it.
    let from = if text.starts_with("{{") {
        text.find("}}")?
    } else {
        0
    };
    let at = from + text[from..].find("time")?;
    let (before, after) = (&text[..at], &text[at + "time".len()..]);
    let after = after.strip_prefix('s').unwrap_or(after);
    Some((count(before).ok()?, after.trim()))
}

fn count(text: &str) -> Result<Count, String> {
    let text = text.trim();
    if let Some(name) = text.strip_prefix("{{").and_then(|t| t.strip_suffix("}}")) {
        let name = name.trim();
        return match is_name(name) {
            true => Ok(Count::Input(name.to_owned())),
            false => Err(format!("`{text}` is not an input")),
        };
    }
    match text.parse() {
        Ok(count) if count > 0 => Ok(Count::Fixed(count)),
        _ => Err(format!("`{text}` is not a whole number from 1")),
    }
}

fn retry(value: &str) -> Result<Retry, String> {
    let (times, then) = value.split_once(" or ").unwrap_or((value, ""));
    let then = match then.trim() {
        "" => Then::Wait,
        "stop" => Then::Stop,
        "skip" => Then::Skip,
        _ => return Err("write it as `2`, `2 or stop`, or `2 or skip`".to_owned()),
    };
    let times = times.trim().parse().ok().filter(|times| *times <= 100);
    let times = times.ok_or("it needs a whole number from 0 to 100")?;
    Ok(Retry { times, then })
}

/// A time as `90s`, `10 minutes`, or `2h`.
fn duration(text: &str) -> Option<Duration> {
    let text = text.trim();
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    let count: u64 = text[..digits].parse().ok().filter(|count| *count > 0)?;
    let seconds = match text[digits..].trim() {
        "s" | "second" | "seconds" => 1,
        "m" | "min" | "minute" | "minutes" => 60,
        "h" | "hour" | "hours" => 3600,
        _ => return None,
    };
    count.checked_mul(seconds).map(Duration::from_secs)
}

fn unknown(what: &str, name: &str, known: &[&str]) -> String {
    match nearest(name, known.iter().copied()) {
        Some(meant) => format!("`{name}` is not a {what}; did you mean `{meant}`?"),
        None => format!("`{name}` is not a {what}"),
    }
}

/// A YAML value that stands for a text.
fn plain(value: &Json) -> Option<String> {
    match value {
        Json::String(text) => Some(text.clone()),
        Json::Number(number) => Some(number.to_string()),
        Json::Bool(yes) => Some(yes.to_string()),
        _ => None,
    }
}

/// The number of the line at `at`, from 1.
fn number(at: usize) -> u32 {
    u32::try_from(at + 1).unwrap_or(u32::MAX)
}

/// What is wrong with a text, each with how many lines above it the text has.
type Wrong = Vec<(u32, String)>;

impl Step {
    /// The steps below it.
    #[must_use]
    pub fn steps(&self) -> &[Self] {
        match &self.kind {
            Kind::Group { steps, .. } => steps,
            _ => &[],
        }
    }

    /// The text that values are inserted into, and the line that it begins on.
    pub(crate) fn template(&self) -> Option<(Result<Template, Wrong>, u32)> {
        match &self.kind {
            Kind::Agent {
                task, task_line, ..
            } => Some((Template::read(task), *task_line)),
            Kind::Ask {
                question,
                question_line,
                ..
            } => Some((Template::read(question), *question_line)),
            Kind::Command { line } => Some((Template::read(line), self.line)),
            Kind::Group { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests;
