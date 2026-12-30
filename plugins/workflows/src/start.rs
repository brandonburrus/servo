//! From the name of a workflow to a run that goes.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_sdk::protocol::{WorkflowGiven, WorkflowNews, WorkflowStart};
use servo_agent_sdk::{
    CallId, CancellationToken, Error, HostedJob, JobSpent, Result, SessionOps, StartRequest,
    StepAgent, WorkflowState, WorkflowSupport, format_count, format_usd,
};

use crate::ask::{self, Allowed, Answer, Findings};
use crate::change::lay_out;
use crate::check::check;
use crate::file::{Count, Entries, Kind, Limits, Parallel, Problem, Repeat, Step, Workflow, parse};
use crate::files;
use crate::folder::{
    self, Closed, FILE, Found, Listed, Place, Scope, Shelves, Shown, copy, missing,
};
use crate::given::Given;
use crate::live::{self, Begin, Hosted, Live, Moment, wanted};
use crate::run::{Run, whole, with_defaults};
use crate::store::{self, Stored};
use crate::value::Value;
use crate::{ID, show};

/// The most characters of an input in the question at a start.
const SHOWN_MAX: usize = 200;

/// The workflows of a session, and what it takes to run one.
pub(crate) struct Workflows {
    shelves: Shelves,
    /// What was there when the plugin was set up. The prompt and the slash commands go by it.
    pub(crate) listed: Listed,
    /// Absent where nothing can run, as when only a listing is made.
    host: Option<WorkflowSupport>,
    /// Held by the one start that goes on.
    starting: tokio::sync::Mutex<()>,
}

/// Whose wish a start is.
pub(crate) enum Who<'a> {
    /// Somebody typed `line`. That is their yes, also for a workflow that is new.
    Person {
        line: &'a str,
        /// Whether the log has yet to say it. A line for the shell is in there already.
        is_news: bool,
    },
    /// The model. Its owner says yes first.
    Model {
        call: Option<&'a CallId>,
        cancel: &'a CancellationToken,
    },
}

impl Who<'_> {
    /// Have the conversation show the line that asked for `workflow`.
    fn log(&self, session: &dyn SessionOps, workflow: &str) {
        if let Self::Person {
            line,
            is_news: true,
        } = self
        {
            let (kind, data) = WorkflowNews::asked(workflow, line.trim_end()).event();
            // The start does not depend on it.
            let _ = session.log_event(ID, &kind, data);
        }
    }
}

impl Workflows {
    pub(crate) fn new(shelves: Shelves, host: Option<WorkflowSupport>) -> Self {
        let listed = shelves.list();
        Self {
            shelves,
            listed,
            host,
            starting: tokio::sync::Mutex::new(()),
        }
    }

    pub(crate) fn shelves(&self) -> &Shelves {
        &self.shelves
    }

    pub(crate) fn host(&self) -> Result<&WorkflowSupport> {
        self.host.as_ref().ok_or_else(no_host)
    }

    /// Hold off every other start and change until the guard is gone.
    ///
    /// # Errors
    ///
    /// When there is one just now.
    pub(crate) fn is_alone(&self) -> Result<tokio::sync::MutexGuard<'_, ()>> {
        self.starting.try_lock().map_err(|_| {
            Error::Invalid("a workflow is just being started or changed in this session".to_owned())
        })
    }

    /// Every workflow as its file is now.
    pub(crate) fn list(&self) -> Listed {
        self.shelves.list()
    }

    /// The files that a run of `workflow` in `at` goes by, and how many more there are: those in
    /// its folder, and then those that are elsewhere.
    ///
    /// # Errors
    ///
    /// The folder cannot be read.
    pub(crate) fn files(
        &self,
        at: &Place,
        workflow: Option<&Workflow>,
    ) -> std::io::Result<(Vec<Shown>, Vec<Shown>, usize)> {
        fn agents(steps: &[Step], folder: &Path, all: &mut Vec<StepAgent>) {
            for step in steps {
                if matches!(step.kind, Kind::Agent { .. }) {
                    all.push(wanted(step, folder.to_path_buf()));
                }
                agents(step.steps(), folder, all);
            }
        }
        let (own, left_out) = folder::shown(at)?;
        let root = at.path();
        let mut all = Vec::new();
        agents(
            workflow.map_or(&[], |workflow| &workflow.steps),
            &root,
            &mut all,
        );
        let host = self.host.iter();
        let paths = host.flat_map(|host| all.iter().flat_map(|step| host.files(step)));
        let paths: BTreeSet<PathBuf> = paths.filter(|path| !path.starts_with(&root)).collect();
        let others = paths
            .iter()
            .map(|path| folder::shown_outside(path, self.shelves.called(path)));
        Ok((own, others.collect(), left_out))
    }

    /// The workflow that somebody calls `name`, which is a path when it has a `/` in it.
    ///
    /// # Errors
    ///
    /// Says that there is none, with those that there are.
    pub(crate) fn find(&self, name: &str, session: Option<&dyn SessionOps>) -> Result<Found> {
        if name.contains('/') {
            let tmp = session.and_then(|session| {
                let dir = session.dir()?;
                Some(dir.join(servo_agent_sdk::SESSION_TMP_DIR))
            });
            let tmp = tmp.ok_or_else(|| {
                Error::Invalid("a workflow can only be named by its path in a session".to_owned())
            })?;
            return Found::written(Path::new(name), &tmp).map_err(Error::Invalid);
        }
        self.shelves.find(name).ok_or_else(|| {
            let listed = self.list().found;
            let names: Vec<&str> = listed.iter().map(|found| found.name.as_str()).collect();
            if self.shelves.holds_back(name) {
                return Error::Invalid(format!(
                    "{name} is a workflow of this project, which is not trusted, so it is not \
                     read\nhint: only the user can trust the project, with `servo trust grant` in \
                     a shell and a new session; without that, start it from a copy in $TMPDIR"
                ));
            }
            Error::Invalid(match names.is_empty() {
                true => format!("there is no workflow called {name}, and no other one"),
                false => format!(
                    "there is no workflow called {name}; there are {}",
                    names.join(", ")
                ),
            })
        })
    }

    /// The workflow called `name` as it was when the plugin was set up, unless it could not be
    /// read.
    pub(crate) fn known(&self, name: &str) -> Option<&Workflow> {
        let found = self.listed.found.iter().find(|found| found.name == name);
        found.and_then(|found| found.read.as_ref().ok())
    }

    /// Whether a workflow can start in `session` now.
    ///
    /// # Errors
    ///
    /// Says why not.
    pub(crate) fn can_start(&self, session: &dyn SessionOps) -> Result<()> {
        if self.host.is_none() {
            return Err(no_host());
        }
        if session.read_only() {
            return Err(Error::Invalid(
                "a read-only session cannot start a workflow".to_owned(),
            ));
        }
        is_free(session)
    }

    /// What is wrong with the inputs that `workflow` is `given`.
    pub(crate) fn wrong(
        &self,
        workflow: &Workflow,
        given: &Given,
        session: &dyn SessionOps,
    ) -> Vec<Wrong> {
        let closed = Closed::of(session);
        let base = session.cwd().unwrap_or_default();
        inputs(workflow, given, &base, &closed)
            .err()
            .unwrap_or_default()
    }

    /// Everything that is wrong with the workflow in `folder`, which has the text of `read`.
    pub(crate) async fn problems(&self, workflow: &Workflow, folder: &Path) -> Vec<Problem> {
        let mut problems = check(workflow);
        problems.extend(self.around(workflow, folder).await.wrong);
        problems.sort();
        problems
    }

    /// What is wrong around a workflow that is right by itself: what its steps name and is not
    /// there, and steps that should only read and are not held to it by their own config.
    async fn around(&self, workflow: &Workflow, folder: &Path) -> Findings {
        let mut found = Findings {
            wrong: missing(workflow, folder),
            ..Findings::default()
        };
        let Some(host) = &self.host else {
            return found;
        };
        found.has_sandbox = host.sandbox().is_some();
        let mut steps: Vec<&Step> = workflow.steps.iter().rev().collect();
        while let Some(step) = steps.pop() {
            steps.extend(step.steps().iter().rev());
            if !matches!(step.kind, Kind::Agent { .. }) {
                continue;
            }
            match host.agent(&wanted(step, folder.to_path_buf())).await {
                Ok(spec) if spec.read_only && !spec.allow_unenforced_read_only => {
                    found.loose.push(step.name.clone());
                }
                Ok(_) => {}
                Err(error) => found.wrong.push(Problem {
                    line: step.line,
                    step: Some(step.name.clone()),
                    text: error.message().to_owned(),
                }),
            }
        }
        found.wrong.sort();
        found
    }

    /// Start `name` in `session` with what was `given` for its inputs.
    ///
    /// # Errors
    ///
    /// Why it does not start. Nothing is left of it then.
    pub(crate) async fn start(
        &self,
        session: Arc<dyn SessionOps>,
        who: Who<'_>,
        name: &str,
        given: &Given,
    ) -> Result<Begun> {
        let host = self.host.clone().ok_or_else(no_host)?;
        self.can_start(session.as_ref())?;
        let _starting = self.is_alone()?;
        let found = self.find(name, Some(session.as_ref()))?;
        let state = session.plugin_dir(ID).ok_or_else(|| {
            Error::Invalid("this session has no folder to keep a run in".to_owned())
        })?;
        if live::of(session.as_ref()).is_none()
            && let Some((dir, mut last)) = store::last(&store::runs(&state))
        {
            // Servo may have exited before it was done with these.
            live::end_all(&dir, &mut last, session.as_ref()).await;
        }
        let (number, dir) = store::next(&store::runs(&state))
            .map_err(|error| Error::Other(format!("the run has no folder: {error}")))?;
        let new = New {
            found: &found,
            given,
            host,
            number,
            dir: &dir,
            state: &state,
        };
        let begun = self.begin(&session, who, new).await;
        match &begun {
            Ok(Begun::Runs(_)) => Allowed::forget(&state),
            // Only this start has put anything there.
            other => {
                let _ = fs::remove_dir_all(&dir);
                if let Ok(Begun::Cancelled) = other {
                    Allowed::forget(&state);
                }
            }
        }
        begun
    }

    /// Go on with the run of `session` that was interrupted, also when another process began it.
    ///
    /// # Errors
    ///
    /// Why it cannot go on.
    pub(crate) async fn resume(
        &self,
        session: Arc<dyn SessionOps>,
        by_owner: bool,
    ) -> Result<Arc<Live>> {
        let host = self.host.clone().ok_or_else(no_host)?;
        if session.read_only() {
            return Err(Error::Invalid(
                "a read-only session cannot resume a workflow".to_owned(),
            ));
        }
        let _starting = self.is_alone()?;
        let live = match live::of(session.as_ref()).filter(|live| live.has_session()) {
            Some(live) => live,
            None => {
                let (moment, dir) = interrupted(session.as_ref()).ok_or_else(|| {
                    Error::Invalid("no workflow of this session is interrupted".to_owned())
                })?;
                let Moment { run, stored, .. } = moment;
                let limits = run.workflow().limits.spend;
                let title = run.workflow().name.clone();
                let before = JobSpent::new(stored.requests, stored.tokens, stored.cost_micros);
                let live = Live::new(Begin {
                    run,
                    stored,
                    dir,
                    host,
                    session: Arc::clone(&session),
                });
                let job = HostedJob::new(ID, title, Arc::new(Hosted(Arc::clone(&live))))
                    .with_limits(limits)
                    .with_before(before);
                live.hosted_as(session.host_job(job).await?);
                live
            }
        };
        live.resume()
            .await
            .map_err(|why| Error::Invalid(format!("{}: {why}", live.name)))?;
        live.told_resumed(by_owner);
        Ok(live)
    }

    /// End the run of `session`, whether it goes on or was interrupted, and get its name.
    ///
    /// # Errors
    ///
    /// When there is none.
    pub(crate) async fn stop(&self, session: &dyn SessionOps, by_owner: bool) -> Result<String> {
        let live = live::of(session).filter(|live| live.has_session());
        if let Some(live) = live.filter(|live| !live.is_over()) {
            match by_owner {
                true => live.stop_for_owner().await,
                false => live.stop("it was stopped").await,
            }
            return Ok(live.name.clone());
        }
        let Some((mut moment, dir)) = interrupted(session) else {
            return Err(none_runs());
        };
        moment.run.stop("it was stopped");
        let Moment { run, stored, .. } = &mut moment;
        stored.record = run.record.clone();
        stored.unpause();
        stored.ended_ms = Some(store::now_ms());
        store::save(&dir, stored)
            .map_err(|error| Error::Other(format!("the run could not be written: {error}")))?;
        live::end_all(&dir, stored, session).await;
        let name = run.workflow().name.clone();
        let ms = stored.lasted_ms(0);
        let mut news = WorkflowNews::ended(&name, stored.number, WorkflowState::Stopped, ms);
        if let WorkflowNews::Ended { by_owner: who, .. } = &mut news {
            *who = by_owner;
        }
        let (kind, data) = news.event();
        session.log_event(ID, &kind, data)?;
        if by_owner {
            session.leave_note(&format!("The user stopped the workflow {name}."))?;
        }
        Ok(name)
    }

    async fn begin(
        &self,
        session: &Arc<dyn SessionOps>,
        who: Who<'_>,
        new: New<'_>,
    ) -> Result<Begun> {
        let New { found, given, .. } = new;
        // Everything from here on goes by the copy, so what is checked and shown is what runs.
        let folder = store::folder(new.dir, 0);
        let closed = Closed::of(session.as_ref());
        copy(&found.at, &Place::of_new(&folder), &closed).map_err(Error::Invalid)?;
        let workflow = match read(&folder)? {
            Ok(workflow) => workflow,
            Err(wrong) => {
                let findings = Findings {
                    wrong,
                    is_broken: true,
                    ..Findings::default()
                };
                return self.settle(session, &who, &new, &findings, None).await;
            }
        };
        let mut findings = self.around(&workflow, &folder).await;
        let holds = session.sandbox().is_none_or(|it| it.keeps_read_only);
        if holds {
            findings.loose.clear();
        }
        if let Who::Model { .. } = who
            && !findings.wrong.is_empty()
        {
            // It can repair that by itself, and the owner need not hear of it.
            return Err(refused(&found.name, &findings.wrong));
        }
        let base = session.cwd().unwrap_or_default();
        let inputs = inputs(&workflow, given, &base, &closed).map_err(misfits)?;
        let is_new = found.scope == Scope::Project && !new.host.is_trusted(&found.name);
        if let Who::Model { call, cancel } = who
            && !Allowed::covers(new.state, &found.name, given)
        {
            let request = question(&workflow, &inputs, found, is_new);
            session.allow_start(request, call, cancel).await?;
        }
        let only_told = !findings.loose.is_empty();
        let was_asked = only_told || !findings.wrong.is_empty();
        if was_asked {
            let settled = self.settle(session, &who, &new, &findings, Some(given));
            match settled.await? {
                Begun::Anyway => {}
                other => return Ok(other),
            }
        }
        if is_new {
            new.host.trust(&found.name)?;
        }
        is_free(session.as_ref())?;
        let limits = workflow.limits.spend;
        let title = workflow.name.clone();
        let run = Run::new(workflow, inputs);
        let mut stored = Stored::new(new.number, &run);
        stored.only_told = only_told;
        stored.from = Some(found.at.path());
        lay_out(session.as_ref(), &stored, &found.name, new.dir);
        let live = Live::new(Begin {
            run,
            stored,
            dir: new.dir.to_path_buf(),
            host: new.host,
            session: Arc::clone(session),
        });
        let job = HostedJob::new(ID, title, Arc::new(Hosted(Arc::clone(&live))));
        let post = session.host_job(job.with_limits(limits)).await?;
        if !was_asked {
            who.log(session.as_ref(), &found.name);
        }
        live.go(post);
        Ok(Begun::Runs(live))
    }

    /// Ask the owner what to do about the `findings`, and see to it.
    async fn settle(
        &self,
        session: &Arc<dyn SessionOps>,
        who: &Who<'_>,
        new: &New<'_>,
        findings: &Findings,
        given: Option<&Given>,
    ) -> Result<Begun> {
        let name = &new.found.name;
        let (line, cancel) = match who {
            Who::Person { line, .. } => (Some(*line), None),
            Who::Model { .. } if findings.is_broken => return Err(refused(name, &findings.wrong)),
            Who::Model { cancel, .. } => (None, Some(*cancel)),
        };
        let session = session.as_ref();
        let answer = findings.ask(name, session, line.is_some(), cancel).await;
        if let Some(label) = answer.label() {
            who.log(session, name);
            findings.log(session, name, label);
        }
        match answer {
            Answer::Run => return Ok(Begun::Anyway),
            Answer::Cancel => return Ok(Begun::Cancelled),
            Answer::Nobody => {
                return Err(match findings.wrong.is_empty() {
                    true => Error::Invalid(findings.said()),
                    false => refused(name, &findings.wrong),
                });
            }
            Answer::Fix => {}
        }
        let has_setting = !findings.loose.is_empty() && findings.has_sandbox;
        if has_setting {
            if !findings.may_turn_on(name, session, cancel).await {
                return Ok(Begun::Cancelled);
            }
            let host = new.host.clone();
            tokio::task::spawn_blocking(move || host.turn_sandbox_on())
                .await
                .map_err(|error| Error::Other(format!("the sandbox stays off: {error}")))??;
            if findings.wrong.is_empty() {
                Allowed::new(name, given).keep(new.state)?;
                return Ok(Begun::SandboxOn);
            }
            session.apply_config_later()?;
        }
        Allowed::new(name, given).keep(new.state)?;
        let first = format!(
            "The check before the start found this:\n\n{}\n\nThey chose that you fix it. The \
             workflow is in {}. Repair that, and see that `workflow check {name}` finds nothing \
             more.",
            told(name, &findings.wrong),
            new.found.at.path().display()
        );
        ask::hand_over(session, name, line.unwrap_or_default(), &first).await?;
        Ok(Begun::Fixing)
    }

    /// Have the start that `line` asked for go on once the session has taken in its config,
    /// which is after the turn that runs.
    pub(crate) async fn after_turn(
        &self,
        session: &dyn SessionOps,
        name: &str,
        line: &str,
    ) -> Result<()> {
        session.apply_config_later()?;
        let first = "The sandbox was off, and they just turned it on. It is on by now.";
        ask::hand_over(session, name, line, first).await
    }
}

/// A start that is being made.
struct New<'a> {
    found: &'a Found,
    given: &'a Given,
    host: WorkflowSupport,
    number: u32,
    /// The folder of the run.
    dir: &'a Path,
    /// The folder of the plugin in the session.
    state: &'a Path,
}

/// What came of a start.
pub(crate) enum Begun {
    Runs(Arc<Live>),
    /// The owner would rather start nothing.
    Cancelled,
    /// The model repairs the workflow in a turn of its own and starts it then.
    Fixing,
    /// The owner has turned the sandbox on. The session has yet to take that in, and then the
    /// same start has their yes.
    SandboxOn,
    /// It goes on as it is.
    Anyway,
}

/// The workflow in `folder`, or what is wrong with its file.
pub(crate) fn read(folder: &Path) -> Result<std::result::Result<Workflow, Vec<Problem>>> {
    let text = fs::read_to_string(folder.join(FILE))
        .map_err(|error| Error::Invalid(format!("{FILE} cannot be read: {error}")))?;
    Ok(parse(&text).and_then(|workflow| {
        let wrong = check(&workflow);
        if wrong.is_empty() {
            Ok(workflow)
        } else {
            Err(wrong)
        }
    }))
}

fn no_host() -> Error {
    Error::Invalid("no workflow can run here: the host has no agents".to_owned())
}

/// The run that `session` has stopped working on and can go on with, with its folder.
pub(crate) fn interrupted(session: &dyn SessionOps) -> Option<(Moment, PathBuf)> {
    let runs = store::runs(&session.plugin_dir(ID)?);
    let (moment, _) = store::interrupted(&runs)?;
    let dir = runs.join(moment.stored.number.to_string());
    // Real, because the sandbox knows a folder by its real path.
    Some((moment, fs::canonicalize(dir).ok()?))
}

pub(crate) fn none_runs() -> Error {
    Error::Invalid("no workflow is running in this session".to_owned())
}

/// Whether `session` can start a run, because the last one is over.
fn is_free(session: &dyn SessionOps) -> Result<()> {
    let moment = match live::of(session) {
        Some(live) if live.is_over() => return Ok(()),
        Some(live) => live.moment(),
        None => match interrupted(session) {
            Some((moment, _)) => moment,
            None => return Ok(()),
        },
    };
    let state = moment.run.state();
    let hint = match state.is_paused() {
        true => "go on with it by `workflow resume`, or end it with `workflow stop`",
        false => "stop it with `workflow stop`, or start one workflow that does both",
    };
    Err(Error::Invalid(format!(
        "{} is still {}, with {}\nhint: a session runs one workflow at a time; {hint}",
        moment.run.workflow().name,
        live::standing(state),
        show::progress(&moment.run)
    )))
}

pub(crate) fn refused(name: &str, problems: &[Problem]) -> Error {
    Error::Invalid(told(name, problems))
}

/// Problems as `workflow check` prints them.
pub(crate) fn told(name: &str, problems: &[Problem]) -> String {
    let lines = problems.iter().map(|problem| {
        let step = problem.step.as_ref();
        let step = step.map_or_else(String::new, |step| format!(" ({step})"));
        format!("{name}/{FILE}:{}{step}: {}", problem.line, problem.text)
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// What is wrong with what an input was given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Wrong {
    pub(crate) input: String,
    pub(crate) text: String,
    /// Whether it was given nothing.
    pub(crate) missing: bool,
}

pub(crate) fn misfits(wrong: Vec<Wrong>) -> Error {
    let wrong = wrong.into_iter().map(|wrong| wrong.text);
    Error::Invalid(wrong.collect::<Vec<_>>().join("\n"))
}

/// The value of each input, from what was given. A file is looked for from `base`.
///
/// # Errors
///
/// Every one that is missing, unknown, or does not fit.
pub(crate) fn inputs(
    workflow: &Workflow,
    given: &Given,
    base: &Path,
    closed: &Closed,
) -> std::result::Result<BTreeMap<String, Value>, Vec<Wrong>> {
    let mut wrong: Vec<Wrong> = Vec::new();
    let mut say = |input: &str, text: String, missing: bool| {
        if !wrong.iter().any(|wrong| wrong.input == input) {
            let input = input.to_owned();
            wrong.push(Wrong {
                input,
                text,
                missing,
            });
        }
    };
    let mut values = BTreeMap::new();
    for (name, given) in given {
        let Some(input) = workflow.inputs.iter().find(|it| it.field.name == *name) else {
            let known: Vec<_> = workflow.inputs.iter().map(|it| &*it.field.name).collect();
            let text = match known.is_empty() {
                true => format!("{name} is no input; {} has none", workflow.name),
                false => format!("{name} is no input; there are {}", known.join(", ")),
            };
            say(name, text, false);
            continue;
        };
        let value = input.field.ty.value(given).and_then(|value| match value {
            Value::File(given) => file(&given, base, closed).map(Value::File),
            Value::Image(given) => {
                let path = file(&given, base, closed)?;
                match files::image(&base.join(&path)) {
                    Some(_) => Ok(Value::Image(path)),
                    None => Err(files::not_an_image(&given)),
                }
            }
            other => Ok(other),
        });
        match value {
            Ok(value) => {
                values.insert(name.clone(), value);
            }
            Err(why) => say(name, format!("{name} {why}"), false),
        }
    }
    let values = match with_defaults(&workflow.inputs, values) {
        Ok(values) => values,
        Err(missing) => {
            for (name, text) in missing {
                say(&name, text, true);
            }
            BTreeMap::new()
        }
    };
    let mut steps: Vec<&Step> = workflow.steps.iter().collect();
    while let Some(step) = steps.pop() {
        steps.extend(step.steps());
        let repeat = step.repeat.as_ref().map(|repeat| match repeat {
            Repeat::Times { count, .. } => count,
            Repeat::Until { most, .. } => most,
        });
        for count in [step.at_once.as_ref(), repeat].into_iter().flatten() {
            if let Count::Input(name) = count
                && let Some(value) = values.get(name)
                && whole(value).is_none()
            {
                let value = value.text();
                let text = format!("{name} has to be a whole number from 1, not {value}");
                say(name, text, false);
            }
        }
    }
    if wrong.is_empty() {
        Ok(values)
    } else {
        Err(wrong)
    }
}

/// The path of a file that somebody named, from `base` when it is in there.
fn file(given: &str, base: &Path, closed: &Closed) -> std::result::Result<String, String> {
    let given = given.trim();
    let given = given.strip_prefix('@').unwrap_or(given);
    let none = |error: std::io::Error| format!("is a file that cannot be read: {given}: {error}");
    let at = fs::canonicalize(base.join(given)).map_err(none)?;
    let about = fs::metadata(&at).map_err(none)?;
    if !about.is_file() {
        return Err(format!("has to be a file, and {given} is none"));
    }
    if about.len() > files::FILE_MAX {
        return Err(format!("is {given}, which has more than 100 MiB"));
    }
    if closed.has(&at) {
        return Err(format!(
            "is {given}, which this session's commands may not read"
        ));
    }
    let base = fs::canonicalize(base).unwrap_or_else(|_| base.to_path_buf());
    let path = at.strip_prefix(&base).unwrap_or(&at);
    let path = path.to_str().ok_or("has a name that is not UTF-8")?;
    Ok(path.to_owned())
}

/// What the owner is asked before the model starts one.
fn question(
    workflow: &Workflow,
    inputs: &BTreeMap<String, Value>,
    found: &Found,
    is_new: bool,
) -> StartRequest {
    let warning = is_new.then(|| {
        "This workflow is new in this project. Starting it also trusts it from here on.".to_owned()
    });
    let given = workflow.inputs.iter().filter_map(|input| {
        let name = &input.field.name;
        let value = inputs.get(name)?;
        let is_file = value.is_file();
        let at = if is_file { "@" } else { "" };
        let entries = value.entries().into_iter();
        let entries: Vec<String> = entries.map(|entry| format!("{at}{entry}")).collect();
        let value = show::brief(&entries.join(", "), SHOWN_MAX);
        Some(WorkflowGiven::new(name, value, is_file))
    });
    let mut steps = Vec::new();
    outline(&workflow.steps, 0, &mut steps);
    let updates = workflow.progress.map(|every| {
        let every = show::steps(every);
        format!("Servo looks in after every {every}, which the limits do not count")
    });
    let start = WorkflowStart::new(&workflow.name, &workflow.description)
        .with_warning(warning)
        .with_inputs(given.collect())
        .with_steps(steps)
        .with_diagram(crate::page::plan(workflow).mermaid())
        .with_limits(stops_at(&workflow.limits))
        .with_updates(updates);
    let argv = vec![
        "workflow".to_owned(),
        "start".to_owned(),
        found.name.clone(),
    ];
    // One that is new here is asked about whatever was said to its name in other projects.
    StartRequest::of_workflow(argv, start)
        .with_keeps(found.scope != Scope::Session)
        .with_asks(is_new)
}

/// What ends a run early, as the question at a start says it.
fn stops_at(limits: &Limits) -> String {
    let spent = spent(limits);
    let time = limits.time.map(servo_agent_sdk::protocol::time_taken);
    let time = time.map(|time| format!("after {time}"));
    let spent = (!spent.is_empty()).then(|| format!("at {}", spent.join(", ")));
    let parts: Vec<String> = [spent, time].into_iter().flatten().collect();
    match parts.is_empty() {
        true => "No limit on cost or time".to_owned(),
        false => format!("Stops {}", parts.join(" or ")),
    }
}

/// What a run may spend, a part for each kind of limit.
fn spent(limits: &Limits) -> Vec<String> {
    let spend = &limits.spend;
    // Exact enough for a limit that a person wrote.
    #[allow(clippy::cast_precision_loss)]
    let cost = spend.cost_micros.map(|cost| format_usd(cost as f64 / 1e6));
    let tokens = spend
        .tokens
        .map(|it| format!("{} tokens", format_count(it)));
    let requests = spend.requests.map(|it| format!("{it} requests"));
    [cost, tokens, requests].into_iter().flatten().collect()
}

/// What a run may use, or that it has no limits of its own.
pub(crate) fn limits(limits: &Limits) -> String {
    let mut parts = spent(limits);
    parts.extend(limits.time.map(servo_agent_sdk::protocol::time_taken));
    if parts.is_empty() {
        return "none of its own".to_owned();
    }
    parts.join(", ")
}

/// What makes a step run more than once, or not at all, and what it runs.
pub(crate) fn notes(step: &Step) -> Vec<String> {
    let count = |count: &Count| match count {
        Count::Fixed(count) => count.to_string(),
        Count::Input(name) => format!("{{{{{name}}}}}"),
    };
    let mut notes = Vec::new();
    if let Some(each) = &step.each {
        notes.push(match &each.from {
            Entries::Input(name) => format!("for each {} in {name}", each.entry),
            Entries::Result(from) => format!("for each {} in {from}", each.entry),
            Entries::Written(list) => format!("for each of {}", list.join(", ")),
        });
    }
    match &step.repeat {
        Some(Repeat::Times { count: times, .. }) => notes.push(format!("{} times", count(times))),
        Some(Repeat::Until { most, .. }) => notes.push(format!("up to {} times", count(most))),
        None => {}
    }
    match &step.kind {
        Kind::Ask { .. } => notes.push("asks you".to_owned()),
        Kind::Command { line } => notes.push(format!("runs {}", show::brief(line, 60))),
        Kind::Group {
            parallel: Parallel::Yes,
            ..
        } => notes.push("in parallel".to_owned()),
        _ => {}
    }
    if step.when.is_some() {
        notes.push("under a condition".to_owned());
    }
    notes
}

/// The steps with their [`notes`], those in a group below it.
pub(crate) fn outline(steps: &[Step], depth: usize, lines: &mut Vec<String>) {
    for step in steps {
        let notes = notes(step);
        let notes = match notes.is_empty() {
            true => String::new(),
            false => format!(": {}", notes.join(", ")),
        };
        lines.push(format!("{}{}{notes}", "  ".repeat(depth), step.name));
        outline(step.steps(), depth + 1, lines);
    }
}

#[cfg(test)]
mod tests;
