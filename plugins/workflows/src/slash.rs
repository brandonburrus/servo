//! What a person types: `/workflows`, and `/<name>` for each workflow.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::workflow_title;
use servo_agent_plugin_sdk::{
    CommandActivity, CommandDoc, Completion, CompletionKind, ConfigApplied, Error,
    FrontendServices, HelpEntry, HelpSection, InputForm, Result, SessionHandle, SessionOps,
    SlashCommand, TakesHandoff,
};

use crate::command::list;
use crate::file::{Input, Workflow};
use crate::folder::Scope;
use crate::given::Given;
use crate::page;
use crate::show;
use crate::start::{Begun, Who, Workflows, limits, outline};
use crate::typed::{self, Typing};
use crate::value::Type;

/// What the "Hand off to" list says of it. The message becomes one of its texts: one that it
/// must have, or else any other.
fn takes(workflow: &Workflow) -> TakesHandoff {
    let is_text = |input: &&Input| input.field.ty == Type::Text;
    let must = |input: &&Input| !input.optional && input.default.is_none();
    let names = |inputs: Vec<&Input>| -> Vec<String> {
        let names = inputs.into_iter().map(|input| input.field.name.clone());
        names.collect()
    };
    let mut inputs = names(
        workflow
            .inputs
            .iter()
            .filter(is_text)
            .filter(must)
            .collect(),
    );
    if inputs.is_empty() {
        inputs = names(workflow.inputs.iter().filter(is_text).collect());
    }
    // The message is one of these, so only what it leaves open is asked for.
    let mut asks = names(workflow.inputs.iter().filter(must).collect());
    if let [only] = &inputs[..] {
        asks.retain(|name| name != only);
    }
    let steps = match workflow.steps.len() {
        1 => "1 step".to_owned(),
        steps => format!("{steps} steps"),
    };
    let about = match asks.is_empty() {
        true => steps,
        false => format!("{steps}, asks for {}", asks.join(", ")),
    };
    TakesHandoff::new(about).with_inputs(inputs)
}

/// The longest list of inputs that `/help` shows after a name.
const USAGE_MAX: usize = 30;

/// `/<name>`: start one workflow.
pub(crate) struct Start {
    workflows: Arc<Workflows>,
    name: String,
    summary: String,
    usage: String,
    details: String,
    inputs: Vec<String>,
}

impl Start {
    /// For a workflow that was there when the plugin was set up.
    pub(crate) fn new(workflows: Arc<Workflows>, workflow: &Workflow) -> Self {
        Self {
            workflows,
            name: workflow.name.clone(),
            summary: show::brief(&workflow.description, 200),
            usage: show::brief(&show::inputs(workflow), USAGE_MAX),
            details: details(workflow),
            inputs: workflow
                .inputs
                .iter()
                .map(|it| it.field.name.clone())
                .collect(),
        }
    }
}

fn details(workflow: &Workflow) -> String {
    let mut lines = Vec::new();
    if !workflow.inputs.is_empty() {
        lines.push("**Inputs**\n".to_owned());
        for input in &workflow.inputs {
            let default = input.default.as_ref();
            let left_out = match (default, input.optional) {
                (Some(default), _) => format!(" (default {})", default.text()),
                (None, true) => " (optional)".to_owned(),
                (None, false) => String::new(),
            };
            let name = &input.field.name;
            lines.push(format!("- `{name}`: {}{left_out}", input.about));
        }
        lines.push(String::new());
    }
    lines.push("**Steps**\n".to_owned());
    let mut steps = Vec::new();
    outline(&workflow.steps, 0, &mut steps);
    for step in steps {
        let text = step.trim_start();
        let depth = step.len() - text.len();
        lines.push(format!("{}- {text}", " ".repeat(depth)));
    }
    lines.push(format!("\nLimits: {}", limits(&workflow.limits)));
    lines.join("\n")
}

/// Start `name` with what the person typed after it, asking for what is missing.
async fn start(
    workflows: &Workflows,
    name: &str,
    args: &str,
    command: &str,
    services: &dyn FrontendServices,
    session: Arc<dyn SessionHandle>,
) -> Result<()> {
    let driver = Arc::clone(&session);
    let session: Arc<dyn SessionOps> = session;
    workflows.can_start(session.as_ref())?;
    let found = workflows.find(name, Some(session.as_ref()))?;
    // One that cannot be read is refused by the start, with all that is wrong with it.
    let mut given = Given::new();
    let mut line = format!("/{} {args}", command.trim());
    if let Ok(workflow) = &found.read {
        given = typed::read(workflow, args).map_err(Error::Invalid)?;
        let mut filled = false;
        loop {
            let wrong = workflows.wrong(workflow, &given, session.as_ref());
            if wrong.is_empty() {
                break;
            }
            let of = |name: &str| {
                let wrong = wrong.iter().find(|wrong| wrong.input == name);
                // That one is missing is seen without a word, the first time.
                let wrong = wrong.filter(|wrong| filled || !wrong.missing)?;
                Some(wrong.text.clone())
            };
            let inputs = workflow.inputs.iter().map(|input| {
                let name = &input.field.name;
                typed::asked(
                    input,
                    given.get(name).cloned().unwrap_or_default(),
                    of(name),
                )
            });
            let title = workflow_title(&workflow.name);
            let form = InputForm::new("Workflows", title, inputs.collect());
            let answer = match services.fill_in(form).await {
                Ok(answer) => answer,
                Err(_) => {
                    let wrong = wrong.iter().map(|wrong| wrong.text.as_str());
                    return Err(Error::Invalid(wrong.collect::<Vec<_>>().join("\n")));
                }
            };
            given = answer.values;
            given.retain(|_, values| !values.is_empty());
            if !answer.sent {
                return services.fill_prompt(&typed::line(command, workflow, &given));
            }
            filled = true;
        }
        if filled {
            line = typed::line(command, workflow, &given);
        }
    }
    let begin = |session, is_news| {
        let who = Who::Person {
            line: &line,
            is_news,
        };
        workflows.start(session, who, name, &given)
    };
    let mut begun = begin(Arc::clone(&session), true).await?;
    if let Begun::SandboxOn = begun {
        begun = match driver.apply_config().await? {
            ConfigApplied::Now(_) => match begin(Arc::clone(&session), false).await? {
                Begun::SandboxOn => {
                    return Err(Error::Invalid(
                        "the sandbox is still off, so the workflow did not start".to_owned(),
                    ));
                }
                begun => begun,
            },
            _ => {
                workflows.after_turn(session.as_ref(), name, &line).await?;
                Begun::Fixing
            }
        };
    }
    match begun {
        // Their line may name inputs that the form has filled in since.
        Begun::Cancelled => services.fill_prompt(&match &found.read {
            Ok(workflow) => typed::line(command, workflow, &given),
            Err(_) => line,
        }),
        _ => Ok(()),
    }
}

/// The rows that finish what is typed after the name of `workflow`.
async fn finish(
    workflow: &Workflow,
    args: &str,
    session: &Arc<dyn SessionHandle>,
) -> Vec<Completion> {
    let (before, path) = match typed::finish(workflow, args) {
        Typing::Rows(rows) => return rows,
        Typing::File { before, typed } => (before, typed),
    };
    let Ok(files) = session.complete(&path).await else {
        return Vec::new();
    };
    let rows = files.rows.into_iter().filter(|row| row.kind.is_none());
    // A path with a space in it would end at that.
    let rows = rows.filter(|row| !row.value.contains(char::is_whitespace));
    let rows = rows.map(|row| {
        let end = if row.value.ends_with('/') { "" } else { " " };
        let value = format!("{before}{}{end}", row.value);
        let label = format!("@{}", row.value);
        let file = Completion::new(value, row.detail).with_label(label);
        file.with_kind(Some(CompletionKind::File))
    });
    rows.collect()
}

#[async_trait]
impl SlashCommand for Start {
    fn name(&self) -> &str {
        &self.name
    }

    fn summary(&self) -> &str {
        &self.summary
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new(format!("Starting {}", workflow_title(&self.name)))
    }

    fn usage(&self) -> &str {
        &self.usage
    }

    fn details(&self) -> &str {
        &self.details
    }

    fn inputs(&self) -> Vec<String> {
        self.inputs.clone()
    }

    async fn completions(
        &self,
        args: &str,
        _services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        match self.workflows.known(&self.name) {
            Some(workflow) => finish(workflow, args, &session).await,
            None => Vec::new(),
        }
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let name = &self.name;
        start(&self.workflows, name, args, name, services, session).await
    }
}

/// `/workflows`: everything about them.
pub(crate) struct Manage {
    workflows: Arc<Workflows>,
}

impl Manage {
    pub(crate) fn new(workflows: Arc<Workflows>) -> Self {
        Self { workflows }
    }
}

const VERBS: [(&str, &str, &str); 6] = [
    (
        "list",
        "",
        "The current run, the workflows, and past runs as text",
    ),
    (
        "start",
        "<name> [input=value]... [text]",
        "Start one, as /<name> does",
    ),
    (
        "save",
        "[name] [--global]",
        "Keep the workflow of the last run in this project, or for all of them",
    ),
    ("resume", "", "Go on with a run that was interrupted"),
    ("stop", "", "Stop the current run"),
    (
        "visualize",
        "[name]",
        "The current run or a workflow as a diagram",
    ),
];

/// The other words for `verb`.
fn aliases(verb: &str) -> &'static [&'static str] {
    match verb {
        "list" => &["ls"],
        "visualize" => &["vis", "viz"],
        _ => &[],
    }
}

/// The verb that `typed` stands for.
fn verb_of(typed: &str) -> &str {
    let mut verbs = VERBS.iter().map(|(verb, ..)| *verb);
    verbs
        .find(|verb| aliases(verb).contains(&typed))
        .unwrap_or(typed)
}

#[async_trait]
impl SlashCommand for Manage {
    fn name(&self) -> &str {
        "workflows"
    }

    fn aliases(&self) -> Vec<&str> {
        vec!["workflow"]
    }

    fn summary(&self) -> &str {
        "Watch the running workflow, repair it, or start one."
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Opening workflows")
            .with_form("list", "Listing workflows")
            .with_form("start", "Starting {}")
            .with_form("save", "Saving the workflow")
            .with_form("resume", "Resuming the workflow")
            .with_form("stop", "Stopping the workflow")
            .with_form("visualize", "Drawing the workflow")
    }

    fn usage(&self) -> &str {
        "[list | start | save | resume | stop | visualize]"
    }

    fn details(&self) -> &str {
        "A workflow is a folder with a `WORKFLOW.md`, in `.servo/workflows/` of the project or in \
         `~/.servo/workflows/`. It says which agents and commands run, in what order, and what \
         each hands to the next. A session runs one at a time, and is told when a step needs a \
         repair and when the run ends."
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        VERBS
            .map(|(name, usage, summary)| {
                let doc = CommandDoc::new(name, summary).with_usage(usage);
                let aliases = aliases(name).iter().map(|&alias| alias.to_owned());
                doc.with_aliases(aliases.collect())
            })
            .to_vec()
    }

    fn help_section(&self) -> Option<HelpSection> {
        let found = self.workflows.listed.found.iter();
        let entries = found.filter_map(|found| {
            let workflow = found.read.as_ref().ok()?;
            let entry = HelpEntry::new(&workflow.name, show::brief(&workflow.description, 200))
                .with_fact("From", found.scope.as_str())
                .with_text(details(workflow))
                // A skill or a command that has its name keeps `/<name>`.
                .with_insert(format!("/workflows start {} ", workflow.name))
                .with_handoff(takes(workflow));
            Some(match workflow.inputs.is_empty() {
                true => entry,
                false => entry.with_fact("Inputs", show::inputs(workflow)),
            })
        });
        let about = "Plans of agents and commands that Servo runs from start to end.";
        let section = HelpSection::new("Workflows", about).with_empty(
            "None yet. Ask Servo to write one, or put a folder with a `WORKFLOW.md` in \
             `.servo/workflows/`.",
        );
        Some(section.with_entries(entries.collect()))
    }

    async fn completions(
        &self,
        args: &str,
        _services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        let Some((verb, rest)) = args.split_once(' ') else {
            let verbs = VERBS
                .iter()
                .filter(|(verb, ..)| verb.starts_with(args) && *verb != verb_of(args));
            return verbs
                .map(|(verb, _, about)| {
                    let takes_a_name = matches!(*verb, "start" | "visualize");
                    let end = if takes_a_name { " " } else { "" };
                    Completion::new(format!("{verb}{end}"), *about).with_label(*verb)
                })
                .collect();
        };
        let (is_start, end) = match verb_of(verb) {
            "start" => (true, " "),
            "visualize" => (false, ""),
            _ => return Vec::new(),
        };
        if let Some((name, typed)) = rest.split_once(' ').filter(|_| is_start) {
            let Some(workflow) = self.workflows.known(name) else {
                return Vec::new();
            };
            let mut rows = finish(workflow, typed, &session).await;
            for row in &mut rows {
                row.value = format!("start {name} {}", row.value);
            }
            return rows;
        }
        let found = self.workflows.listed.found.iter();
        let fits = found.filter(|found| found.name.starts_with(rest));
        fits.filter_map(|found| {
            let workflow = found.read.as_ref().ok()?;
            let about = show::brief(&workflow.description, 80);
            let row = Completion::new(format!("{verb} {}{end}", found.name), about);
            Some(row.with_label(found.name.clone()))
        })
        .collect()
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let args = args.trim();
        let (verb, rest) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
        match (verb_of(verb), rest.trim()) {
            ("", "") if page::attend(&self.workflows, services, Arc::clone(&session)).await => {
                Ok(())
            }
            ("" | "list", "") => {
                let said = list(&self.workflows, session.as_ref());
                services.print(&format!("```\n{}\n```", session.redact_text(&said)));
                Ok(())
            }
            ("start", "") => Err(Error::Invalid(
                "/workflows start needs the name of a workflow".to_owned(),
            )),
            ("start", rest) => {
                let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                let command = format!("workflows start {name}");
                start(&self.workflows, name, args, &command, services, session).await
            }
            ("stop", "") => {
                self.workflows.stop(session.as_ref(), true).await?;
                Ok(())
            }
            ("save", rest) => {
                let (mut name, mut scope) = (None, Scope::Project);
                for word in rest.split_whitespace() {
                    match word {
                        "--global" => scope = Scope::User,
                        word if name.is_none() && !word.starts_with('-') => name = Some(word),
                        _ => {
                            return Err(Error::Invalid(
                                "/workflows save takes one name, and --global".to_owned(),
                            ));
                        }
                    }
                }
                let saved = self.workflows.save(session.as_ref(), name, scope, None);
                services.print(&format!("Saved it to `{}`.", saved.await?.display()));
                Ok(())
            }
            ("resume", "") => {
                self.workflows.resume(session, true).await?;
                Ok(())
            }
            ("visualize", name) => page::visualize(&self.workflows, services, session, name).await,
            _ => Err(Error::Invalid(format!(
                "/workflows does not know `{args}`; it takes list, start <name>, save, resume, stop, \
                 or visualize [name]"
            ))),
        }
    }
}

#[cfg(test)]
mod tests;
