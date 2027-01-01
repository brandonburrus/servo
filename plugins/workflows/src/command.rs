//! The `workflow` command: a part for the session that runs a workflow, and one for a step.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    Audience, Command, CommandEffect, CommandIo, CommandSpec, Error, Invocation, Result, SessionOps,
};
use tokio::io::{AsyncWrite, AsyncWriteExt};

use crate::change::{Call, lay_out};
use crate::file::step_count;
use crate::folder::{Closed, FILE, Found, Scope, shown};
use crate::live::{self, Live, Moment};
use crate::run::Progress;
use crate::start::{Begun, Who, Workflows, interrupted, none_runs, told};
use crate::{ID, given, graph, show, store};

const SUMMARY: &str = "Use when the user wants to orchestrate multi-agent workflows. Run a workflow \
     of agents and commands, watch it, and repair it while it runs. Use `workflow start`; \
     the end is reported here by itself.";

const USAGE: &str = "usage: workflow list
       workflow guide
       workflow read   <name | folder>
       workflow check  <name | folder>
       workflow start  <name | folder> [input=value]...
       workflow show   [<step>] [--run <n>] [--json]
       workflow redo   <step>
       workflow finish <step> [name=value]...
       workflow skip   <step>
       workflow change
       workflow save   [<name>]
       workflow progress <n> steps | off
       workflow resume
       workflow stop";

const STEP_USAGE: &str = "usage: workflow finish <name>=<value>...";

pub(crate) const GUIDE: &str = include_str!("guide.md");

fn help() -> String {
    format!(
        "{USAGE}

Run `workflow <subcommand> --help` for one of them.

A workflow is a folder with a plan in Markdown: which agents and commands run, in what order,
and what each hands to the next. `workflow list` shows the ones that are here,
`workflow read` prints the file of one, and `workflow guide` prints how to write one,
also with a Python script that decides what comes next.

`workflow start` checks the workflow and its inputs, asks the user, and returns. The run goes
on behind it as a job, and this session is told by itself when a step needs a repair and when
the run ends. So end your turn after a start, and never wait with `sleep` or poll
`workflow show`. A session runs one workflow at a time.

A step is named by its heading. `Test#2` is the second time that it was started, and a name
with a space in it needs quotes. The steps are agents of this session: `agent send` tells one
that works something, and `agent transcript` shows what it did.

Exit codes: 0 on success, 2 when a command cannot be read or is refused, 1 for any other
failure and for a check that found something."
    )
}

fn pages(spec: CommandSpec) -> CommandSpec {
    let page = |name, usage: &str, text: &str| (name, format!("usage: workflow {usage}\n\n{text}"));
    let pages = [
        page(
            "list",
            "list",
            "List the workflows that can be started, the current run, and past ones.",
        ),
        page(
            "guide",
            "guide",
            "Print how to write a workflow, with every setting.",
        ),
        page(
            "read",
            "read <name | folder>",
            "Print where a workflow is, its WORKFLOW.md, and the names of its other files.",
        ),
        page(
            "check",
            "check <name | folder>",
            "Say everything that is wrong with a workflow. It runs nothing. A folder has to be in \
             this session's\ntemporary folder.\n\nExit codes: 0 when nothing is wrong, 1 when \
             something is, 2 when there is no such workflow.",
        ),
        page(
            "start",
            "start <name | folder> [input=value]...",
            "Start a workflow and return at once. The user is asked first. A list is given by \
             repeating its\nname, and `input=-` reads a value from standard input. The end \
             reaches this session by itself, so\nend your turn.",
        ),
        page(
            "show",
            "show [<step>] [--run <n>] [--json]",
            "Show the steps of the current or last run, or one step in full: its task, its \
             results, and what it\nsaid.\n\nOptions:\n  --run <n>  show a past run by its \
             number in `workflow list`\n  --json     print the run as JSON",
        ),
        page(
            "redo",
            "redo <step>",
            "Run a failed step or group again, with a new agent.",
        ),
        page(
            "finish",
            "finish <step> [name=value]...",
            "Give the results of a failed step by hand, and go on. A list is given by repeating \
             its name, and\n`name=-` reads a value from standard input. A loop whose rounds ran \
             out takes no results: its last\nround counts.\n\nIn a step of a workflow, \
             `workflow finish <name>=<value>...` hands back its own results.",
        ),
        page(
            "skip",
            "skip <step>",
            "Go on without a failed step. It gives no results.",
        ),
        page(
            "change",
            "change",
            "Have the current run go on by its edited workflow, and print what differs. \
             `workflow show` names the\nfolder to edit. A change applies to steps that have not \
             started, and to the next round of a loop.\nA step that has started cannot be \
             removed, renamed, or moved. One mistake, and the run goes on as it\nwas. Raising \
             `limits` asks the user.",
        ),
        page(
            "save",
            "save [<name>]",
            "Write the workflow of the current or last run, with its changes, to \
             .servo/workflows/<name>/ in the\nproject. The user is asked first. Without a name \
             it keeps its own.",
        ),
        page(
            "progress",
            "progress <n> steps | off",
            "Say after how many steps of the current run this session is told how it stands. It \
             holds for this\nrun and does not change the file. Failures, limits, and the end are \
             always told.",
        ),
        page(
            "resume",
            "resume",
            "Go on with a run that was interrupted by a restart or stopped at a limit. A step that \
             was cut off\nstarts again, and what has finished is kept. At a limit, raise that \
             first.",
        ),
        page(
            "stop",
            "stop",
            "End the current run and stop everything in it.",
        ),
    ];
    pages
        .into_iter()
        .fold(spec, |spec, (name, help)| spec.with_subcommand(name, help))
}

/// The model-facing `workflow` command.
pub(crate) struct WorkflowCommand {
    workflows: Arc<Workflows>,
}

/// What a line asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    List,
    Guide,
    Read(String),
    Check(String),
    Start(String, Vec<String>),
    Show {
        step: Option<String>,
        run: Option<u32>,
        json: bool,
    },
    Redo(String),
    Finish(String, Vec<String>),
    Skip(String),
    Change,
    Save(Option<String>),
    /// After how many steps, or 0 for never.
    Progress(u32),
    Resume,
    Stop,
}

impl WorkflowCommand {
    pub(crate) fn new(workflows: Arc<Workflows>) -> Self {
        Self { workflows }
    }

    async fn answer(
        &self,
        request: Request,
        session: &Arc<dyn SessionOps>,
        invocation: &Invocation,
    ) -> Result<(String, i32)> {
        let said = match request {
            Request::Guide => GUIDE.to_owned(),
            Request::List => {
                let said = list(&self.workflows, session.as_ref());
                match self.workflows.list().found.is_empty() {
                    true => said,
                    false => format!("{said}\n\n`workflow read <name>` prints the file of one."),
                }
            }
            Request::Read(name) => {
                let found = self.workflows.find(&name, Some(session.as_ref()))?;
                definition(&found, &Closed::of(session.as_ref()))?
            }
            Request::Check(name) => {
                let found = self.workflows.find(&name, Some(session.as_ref()))?;
                return Ok(checked(&self.workflows, &found).await);
            }
            Request::Start(name, words) => {
                let given = given::read(&words, invocation.stdin.as_deref())
                    .map_err(|wrong| Error::Invalid(wrong.join("\n")))?;
                let line = format!("workflow start {name} {}", words.join(" "));
                let who = match invocation.by_person() {
                    true => Who::Person {
                        line: &line,
                        is_news: false,
                    },
                    false => Who::Model {
                        call: invocation.call_id.as_ref(),
                        cancel: &invocation.cancel,
                    },
                };
                // The question takes as long as its owner does.
                let _paused = invocation.pause_timeout();
                let begun = self
                    .workflows
                    .start(Arc::clone(session), who, &name, &given);
                match begun.await? {
                    Begun::Runs(live) => format!(
                        "Started {}. You are told when a step needs you and when it ends, so end \
                         your turn.",
                        live.name
                    ),
                    Begun::Fixing => {
                        "It has not started. It is repaired first, in a turn of its own.".to_owned()
                    }
                    Begun::SandboxOn => {
                        let session = session.as_ref();
                        self.workflows.after_turn(session, &name, &line).await?;
                        "It has not started yet. The user turned the sandbox on for it, which \
                         applies once your turn ends, and then you are told to start it. End your \
                         turn now."
                            .to_owned()
                    }
                    Begun::Cancelled | Begun::Anyway => {
                        return Err(Error::Invalid(format!(
                            "{name} did not start: the user was told what is wrong and cancelled \
                             it. Do not start it again, and change no setting for it, unless they \
                             ask"
                        )));
                    }
                }
            }
            Request::Show { step, run, json } => {
                let moment = moment(session.as_ref(), run)?;
                match step {
                    Some(step) => show::step(&moment, work_named(&moment, &step)?),
                    None if json => graph::json(&moment).to_string(),
                    None => {
                        let table = show::table(&moment);
                        let edited = moment.goes_on().then(|| edited(session.as_ref(), &moment));
                        match edited.flatten() {
                            Some(at) => format!(
                                "{table}\n\nIts workflow is in {}. After an edit there, `workflow \
                                 change` applies it.",
                                at.display()
                            ),
                            None => table,
                        }
                    }
                }
            }
            Request::Redo(step) => {
                let live = current(session.as_ref())?;
                live.change(|run| run.redo(&step)).map_err(Error::Invalid)?;
                format!("{step} runs again.")
            }
            Request::Finish(step, words) => {
                let live = current(session.as_ref())?;
                let given = given::read(&words, invocation.stdin.as_deref())
                    .map_err(|wrong| Error::Invalid(wrong.join("\n")))?;
                let given = live
                    .handed_by_hand(&step, given, session.as_ref(), invocation)
                    .await
                    .map_err(|wrong| Error::Invalid(wrong.join("\n")))?;
                live.finish_by_hand(&step, &given).map_err(Error::Invalid)?;
                format!("{step} is finished, and the run goes on.")
            }
            Request::Skip(step) => {
                let live = current(session.as_ref())?;
                live.change(|run| run.skip(&step)).map_err(Error::Invalid)?;
                format!("The run goes on without {step}.")
            }
            Request::Change => {
                let _paused = invocation.pause_timeout();
                self.workflows.change(session, &call(invocation)).await?
            }
            Request::Save(name) => {
                let _paused = invocation.pause_timeout();
                let call = (!invocation.by_person()).then(|| call(invocation));
                let (session, name) = (session.as_ref(), name.as_deref());
                let saved = self
                    .workflows
                    .save(session, name, Scope::Project, call.as_ref());
                format!("Saved it to {}.", saved.await?.display())
            }
            Request::Progress(every) => {
                let live = current(session.as_ref())?;
                let left = live.told_every(every);
                match every {
                    0 => "You will be told only when a step needs you, a limit stops the run, or \
                          it ends."
                        .to_owned(),
                    every => format!(
                        "You will be told after every {}. The next time is after {left} more.",
                        show::steps(every)
                    ),
                }
            }
            Request::Resume => {
                let live = self.workflows.resume(Arc::clone(session), false).await?;
                format!(
                    "{} goes on. You are told when a step needs you and when it ends, so end your \
                     turn.",
                    live.name
                )
            }
            Request::Stop => {
                let name = self.workflows.stop(session.as_ref(), false).await?;
                format!("Stopped {name}.")
            }
        };
        Ok((said, 0))
    }
}

fn call(invocation: &Invocation) -> Call<'_> {
    Call {
        id: invocation.call_id.as_ref(),
        cancel: &invocation.cancel,
    }
}

/// Where the session can edit the workflow of a run that goes on.
fn edited(session: &dyn SessionOps, moment: &Moment) -> Option<std::path::PathBuf> {
    let dir = runs_of(session)?.join(moment.stored.number.to_string());
    lay_out(session, &moment.stored, &moment.run.workflow().name, &dir)
}

/// The run of `session` that is not over.
pub(crate) fn current(session: &dyn SessionOps) -> Result<Arc<Live>> {
    let live = live::of(session).filter(|live| live.has_session() && !live.is_over());
    live.ok_or_else(|| match interrupted(session) {
        Some((moment, _)) => Error::Invalid(format!(
            "{} is interrupted; `workflow resume` goes on with it",
            moment.run.workflow().name
        )),
        None => none_runs(),
    })
}

/// How the run with this number is, or the newest one.
pub(crate) fn moment(session: &dyn SessionOps, number: Option<u32>) -> Result<Moment> {
    if let Some(live) = live::of(session)
        && number.is_none_or(|number| number == live.number)
    {
        return Ok(live.moment());
    }
    let runs = runs_of(session);
    let runs = runs.ok_or_else(|| Error::Invalid("this session keeps no runs".to_owned()))?;
    match number {
        Some(number) if store::numbers(&runs).contains(&number) => store::load(&runs, number)
            .map_err(|error| Error::Other(format!("run {number} cannot be read: {error}"))),
        Some(number) => Err(Error::Invalid(format!(
            "there is no run {number}; `workflow list` has the runs of this session"
        ))),
        None => store::newest(&runs).ok_or_else(|| match store::unreadable(&runs) {
            Some(why) => Error::Other(why),
            None => Error::Invalid("no workflow has run in this session".to_owned()),
        }),
    }
}

pub(crate) fn runs_of(session: &dyn SessionOps) -> Option<std::path::PathBuf> {
    Some(store::runs(&session.plugin_dir(ID)?))
}

/// The work that somebody calls `name`: a heading, or one with its number.
///
/// # Errors
///
/// Says that nothing has this name, that it has not started, or that several have it.
pub(crate) fn work_named(moment: &Moment, name: &str) -> Result<usize> {
    let run = &moment.run;
    let is = |other: &str| other.eq_ignore_ascii_case(name.trim());
    let works = 0..run.record.works.len();
    if let Some(work) = works.clone().find(|work| is(&run.name(*work))) {
        return Ok(work);
    }
    let fits: Vec<usize> = works.filter(|work| is(&run.step(*work).name)).collect();
    if let [one] = fits.as_slice() {
        return Ok(*one);
    }
    if !fits.is_empty() {
        let names: Vec<_> = fits
            .iter()
            .take(20)
            .map(|work| show::titled_in_full(run, *work))
            .collect();
        let more = match fits.len().saturating_sub(20) {
            0 => String::new(),
            more => format!(", and {more} more"),
        };
        return Err(Error::Invalid(format!(
            "{name} was started several times: {}{more}",
            names.join(", ")
        )));
    }
    let rows = show::rows(run);
    Err(Error::Invalid(
        match rows.iter().find(|row| is(&row.name)) {
            Some(row) if row.state == Progress::Waiting => format!("{} has not started", row.name),
            Some(row) => format!("{} did not run: it is {}", row.name, show::state(row.state)),
            None => format!("no step is called {name}; `workflow show` has them all"),
        },
    ))
}

/// The workflows here, the current run, and past ones.
pub(crate) fn list(workflows: &Workflows, session: &dyn SessionOps) -> String {
    let listed = workflows.list();
    let mut parts = Vec::new();
    let mut cells = vec![["NAME", "SCOPE", "INPUTS", "DESCRIPTION"].map(str::to_owned)];
    for found in &listed.found {
        let (inputs, about) = match &found.read {
            Ok(workflow) => (
                show::inputs(workflow),
                show::brief(&workflow.description, 80),
            ),
            Err(wrong) => (
                String::new(),
                format!("does not work: {}", show::brief(&wrong[0].text, 80)),
            ),
        };
        let scope = found.scope.as_str().to_owned();
        cells.push([found.name.clone(), scope, inputs, about]);
    }
    parts.push(match cells.len() {
        1 => "no workflows here; `workflow guide` says how to write one".to_owned(),
        _ => show::aligned(&cells),
    });
    let current = live::of(session);
    let mut cells = vec![["RUN", "WORKFLOW", "STATE", "STEPS"].map(str::to_owned)];
    let numbers = runs_of(session).map(|runs| (store::numbers(&runs), runs));
    if let Some((numbers, runs)) = numbers {
        for number in numbers.into_iter().rev() {
            let live = current.as_ref().filter(|live| live.number == number);
            let moment = match live {
                Some(live) => live.moment(),
                None => match store::load(&runs, number) {
                    Ok(moment) => moment,
                    Err(_) => continue,
                },
            };
            cells.push([
                number.to_string(),
                moment.run.workflow().name.clone(),
                live::standing(moment.run.state()).to_string(),
                show::progress(&moment.run),
            ]);
        }
    }
    if cells.len() > 1 {
        parts.push(show::aligned(&cells));
    }
    // The newest one may be what somebody looks for.
    let unreadable = runs_of(session).and_then(|runs| store::unreadable(&runs));
    parts.extend(unreadable.filter(|_| current.is_none()));
    parts.join("\n\n")
}

/// Where the workflow `found` is, its text, and what else is in its folder.
///
/// # Errors
///
/// Says why it cannot be read, also when it is `closed`.
fn definition(found: &Found, closed: &Closed) -> Result<String> {
    let folder = found.at.path();
    let file = folder.join(FILE);
    if closed.has(&file) {
        return Err(Error::Invalid(format!(
            "this session's commands may not read {}",
            file.display()
        )));
    }
    let (files, left_out) = shown(&found.at)
        .map_err(|error| Error::Other(format!("{} cannot be read: {error}", folder.display())))?;
    let mut files = files.into_iter();
    // It is the first, because a folder without one is no workflow.
    let text = files
        .next()
        .map(|file| file.text)
        .unwrap_or(Ok(String::new()));
    let text =
        text.map_err(|why| Error::Other(format!("{} cannot be read: {why}", file.display())))?;
    let mut said = format!("{}\n\n{}", file.display(), text.trim_end());
    let others: Vec<String> = files.map(|file| format!("- {}", file.name)).collect();
    if !others.is_empty() {
        said.push_str(&format!("\n\nOther files:\n{}", others.join("\n")));
        if left_out > 0 {
            said.push_str(&format!("\n- and {left_out} more"));
        }
    }
    Ok(said)
}

/// What `workflow check` prints for `found`, and its exit code.
pub(crate) async fn checked(workflows: &Workflows, found: &Found) -> (String, i32) {
    let problems = match &found.read {
        Ok(workflow) => workflows.problems(workflow, &found.at.path()).await,
        Err(problems) => problems.clone(),
    };
    if problems.is_empty() {
        return (format!("{} is right.", found.name), 0);
    }
    (told(&found.name, &problems), 1)
}

#[async_trait]
impl Command for WorkflowCommand {
    fn spec(&self) -> CommandSpec {
        pages(CommandSpec::new("workflow", SUMMARY, help()))
    }

    /// Without write access nothing is started, and all else only reads.
    fn honors_read_only(&self) -> bool {
        true
    }

    fn audience(&self) -> Audience {
        Audience::Coordinator
    }

    /// `start` asks by itself, in every mode. `redo`, `change` and `resume` put models to work.
    async fn effect(&self, argv: &[String]) -> CommandEffect {
        match argv.first().map(String::as_str) {
            Some("redo")
                if argv
                    .get(1)
                    .is_some_and(|word| word != "--help" && word != "-h") =>
            {
                CommandEffect::Acts
            }
            Some("resume" | "change") if argv.len() == 1 => CommandEffect::Acts,
            _ => CommandEffect::Session,
        }
    }

    async fn help(&self, invocation: Invocation, mut io: CommandIo) -> Result<Option<i32>> {
        let session = invocation.session.as_ref();
        let is_step = session.is_some_and(|session| session.assignment().is_some());
        // The host answers for a subcommand, whose page has the words for a step too.
        if !is_step || invocation.argv.len() > 1 {
            return Ok(None);
        }
        let text = format!(
            "{STEP_USAGE}\n\nHand back the results of this step, all of them in one call. A list \
             is given by repeating its name,\nand `name=-` reads a value from standard input.\n"
        );
        say(io.stdout(), &text).await;
        Ok(Some(0))
    }

    /// It does its work inside Servo, and what it starts is held to the session's own network.
    fn has_network(&self) -> bool {
        false
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let Some(session) = invocation.session.clone() else {
            say(io.stderr(), "error: no session is hosting this command\n").await;
            return Ok(1);
        };
        if let Some(assignment) = session.assignment() {
            let Some(("finish", words)) = invocation
                .argv
                .split_first()
                .map(|(verb, words)| (verb.as_str(), words))
            else {
                say(
                    io.stderr(),
                    &format!("error: a step can only hand back its results\n{STEP_USAGE}\n"),
                )
                .await;
                return Ok(2);
            };
            return match assignment.hand_back(words, &invocation).await {
                Ok(said) => {
                    say(io.stdout(), &format!("{said}\n")).await;
                    Ok(0)
                }
                Err(refused) => {
                    let mut text = String::new();
                    for problem in &refused.problems {
                        text.push_str(&format!("error: {}\n", session.redact_text(problem)));
                    }
                    text.push_str(&format!("hint: {}\n", refused.hint));
                    say(io.stderr(), &text).await;
                    Ok(2)
                }
            };
        }
        let answered = match parse_line(&invocation.argv) {
            Ok(request) => self.answer(request, &session, &invocation).await,
            Err(problem) => Err(Error::Invalid(format!("{problem}\n{USAGE}"))),
        };
        match answered {
            Ok((said, code)) => {
                say(
                    io.stdout(),
                    &format!("{}\n", session.redact_text(said.trim_end())),
                )
                .await;
                Ok(code)
            }
            Err(error) => {
                let message = session.redact_text(error.message());
                say(io.stderr(), &format!("error: {message}\n")).await;
                Ok(match error {
                    Error::Invalid(_) => 2,
                    _ => 1,
                })
            }
        }
    }
}

/// Nobody is left to hear of an output that cannot be written.
async fn say(to: &mut (impl AsyncWrite + Unpin + ?Sized), text: &str) {
    let _ = to.write_all(text.as_bytes()).await;
    let _ = to.flush().await;
}

fn parse_line(argv: &[String]) -> std::result::Result<Request, String> {
    let Some((verb, rest)) = argv.split_first() else {
        return Err("a subcommand is missing".to_owned());
    };
    let none = |request: Request| match rest {
        [] => Ok(request),
        _ => Err(format!("workflow {verb} takes no arguments")),
    };
    let one = |what: &str| match rest {
        [one] if !one.starts_with('-') => Ok(one.clone()),
        _ => Err(format!("workflow {verb} takes {what}")),
    };
    let first = |what: &str| match rest.split_first() {
        Some((first, rest)) if !first.starts_with('-') => Ok((first.clone(), rest.to_vec())),
        _ => Err(format!("workflow {verb} needs {what}")),
    };
    match verb.as_str() {
        "list" | "ls" => none(Request::List),
        "guide" => none(Request::Guide),
        "resume" => none(Request::Resume),
        "stop" => none(Request::Stop),
        "progress" => match rest.join(" ").as_str() {
            "off" => Ok(Request::Progress(0)),
            count => step_count(count).map(Request::Progress).ok_or_else(|| {
                "workflow progress takes a number of steps from 1, or off".to_owned()
            }),
        },
        "change" => none(Request::Change),
        "save" if rest.is_empty() => Ok(Request::Save(None)),
        "save" => one("one name").map(|name| Request::Save(Some(name))),
        "read" => one("one workflow, by its name or folder").map(Request::Read),
        "check" => one("one workflow, by its name or folder").map(Request::Check),
        "redo" => one("one step").map(Request::Redo),
        "skip" => one("one step").map(Request::Skip),
        "start" => first("the name of a workflow").map(|(name, words)| Request::Start(name, words)),
        "finish" => first("a step").map(|(step, words)| Request::Finish(step, words)),
        "show" => show_line(rest),
        other => Err(format!("workflow has no subcommand {other}")),
    }
}

fn show_line(rest: &[String]) -> std::result::Result<Request, String> {
    let (mut step, mut run, mut json) = (None, None, false);
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        let number = match word.strip_prefix("--run") {
            Some("") => Some(words.next().map(String::as_str).unwrap_or_default()),
            Some(rest) => rest.strip_prefix('='),
            None => None,
        };
        if let Some(number) = number {
            let read = number.parse();
            run = Some(read.map_err(|_| "--run takes the number of a run".to_owned())?);
        } else if word == "--json" {
            json = true;
        } else if word.starts_with('-') {
            return Err(format!("workflow show has no option {word}"));
        } else if step.replace(word.clone()).is_some() {
            return Err(
                "workflow show takes one step; a name with a space needs quotes".to_owned(),
            );
        }
    }
    if json && step.is_some() {
        return Err("--json prints the whole run, so it takes no step".to_owned());
    }
    Ok(Request::Show { step, run, json })
}

/// Whether the text of the guide has an example that works.
#[cfg(test)]
pub(crate) fn guides_example() -> crate::file::Workflow {
    let from = GUIDE.find("```markdown\n").expect("an example") + "```markdown\n".len();
    let text = &GUIDE[from..];
    let text = &text[..text.find("\n```").expect("its end")];
    crate::file::parse(text).expect("the example is right")
}

#[cfg(test)]
mod tests;
