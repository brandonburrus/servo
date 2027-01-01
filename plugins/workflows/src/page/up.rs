//! `/workflows` while it is up: it follows the run, and does what the person asks for.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::future::join_all;
use serde_json::Value;
use servo_agent_plugin_sdk::protocol::WorkflowRepair;
use servo_agent_plugin_sdk::{
    ChildHandle, Diagram, Error, FrontendServices, Message, OpenPage, Page, PageAct, PageAnswer,
    PageChoice, PagePart, PageQuestion, Result, SessionHandle, SessionOps, ToolCall, Transcript,
};
use tokio::time::{Interval, MissedTickBehavior};

use super::chart::title;
use super::files::Files;
use super::{
    DEFINITION, DIAGRAM, FOLD, OPEN, PAST_MAX, PREVIEW_LINES, REDO, RESUME, RUN, Redact, SKIP,
    STOP, Screen, WORKFLOW, end_of,
};
use crate::command::{current, runs_of};
use crate::file::Workflow;
use crate::folder::{Found, Place};
use crate::live::{self, Moment};
use crate::show;
use crate::start::Workflows;
use crate::store;

/// How often the run is looked at while the page is up.
const REFRESH: Duration = Duration::from_secs(1);

/// How often the workflows are read again meanwhile, whose files seldom change.
const REREAD: Duration = Duration::from_secs(5);

/// How far back in an agent's log to look for its last lines.
const EVENTS: usize = 40;

/// What the pages are about, as it is now.
struct Up<'a> {
    workflows: &'a Workflows,
    services: &'a dyn FrontendServices,
    session: Arc<dyn SessionHandle>,
    /// The runs that are over, which don't change.
    past: Vec<Arc<Moment>>,
    /// The workflows, and when they were read.
    found: (Arc<Vec<Found>>, Instant),
    screen: Screen,
}

/// What a diagram draws.
enum Drawn {
    /// The run with this number, folded or not once somebody has said so.
    Run(u32, Option<bool>),
    Workflow(Box<Workflow>),
}

impl Drawn {
    /// The id of the row that it is of.
    fn row(&self) -> String {
        match self {
            Self::Run(number, _) => format!("{RUN}{number}"),
            Self::Workflow(workflow) => format!("{WORKFLOW}{}", workflow.name),
        }
    }
}

/// Show the list until the person closes it. Says whether the surface has pages.
pub(crate) async fn attend(
    workflows: &Workflows,
    services: &dyn FrontendServices,
    session: Arc<dyn SessionHandle>,
) -> bool {
    let mut up = Up::new(workflows, services, session).await;
    let Ok(page) = services.open_page(up.screen.opening()).await else {
        return false;
    };
    let mut tick = ticks();
    loop {
        let act = tokio::select! {
            act = page.next() => act,
            _ = tick.tick() => {
                if up.refresh().await {
                    page.show(up.screen.page());
                }
                continue;
            }
        };
        let Some(act) = act else {
            return true;
        };
        match (act.action.as_str(), up.drawn(act.row().unwrap_or_default())) {
            // A surface that has shown one page has room for another.
            (DIAGRAM, Some(drawn)) => drop(up.diagram(drawn).await),
            (DEFINITION, _) => up.definition(&*page, act.row().unwrap_or_default()).await,
            _ => up.does(&*page, &act).await,
        }
        up.refresh().await;
        page.show(up.screen.page());
    }
}

/// Show the diagram of the current run, or of the workflow called `name`. A surface without
/// pages gets the Mermaid text.
///
/// # Errors
///
/// When nothing runs and no name is given, or no workflow has that name.
pub(crate) async fn visualize(
    workflows: &Workflows,
    services: &dyn FrontendServices,
    session: Arc<dyn SessionHandle>,
    name: &str,
) -> Result<()> {
    let live = current(session.as_ref()).ok();
    let live = live.filter(|live| name.is_empty() || live.name == name);
    let drawn = match (live, name) {
        (Some(live), _) => Drawn::Run(live.number, None),
        (None, "") => {
            return Err(Error::Invalid(
                "no workflow is running; name one, as in /workflows visualize <name>".to_owned(),
            ));
        }
        (None, name) => {
            let found = workflows.find(name, Some(session.as_ref()))?;
            Drawn::Workflow(found.read.map(Box::new).map_err(|_| {
                Error::Invalid(format!("{name} cannot be read; /workflows says why"))
            })?)
        }
    };
    let mut up = Up::new(workflows, services, session).await;
    if let Err(text) = up.diagram(drawn).await {
        services.print(&format!("```mermaid\n{text}\n```"));
    }
    Ok(())
}

fn ticks() -> Interval {
    let mut tick = tokio::time::interval(REFRESH);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // The first one comes at once, and the page is as new as that.
    tick.reset();
    tick
}

/// The newest runs of the session that it no longer holds.
fn past(session: &dyn SessionOps) -> Vec<Arc<Moment>> {
    let held = live::of(session).map(|live| live.number);
    let Some(runs) = runs_of(session) else {
        return Vec::new();
    };
    let numbers = store::numbers(&runs).into_iter().rev();
    let numbers = numbers.filter(|number| Some(*number) != held);
    let moments = numbers.filter_map(|number| store::load(&runs, number).ok().map(Arc::new));
    moments.take(PAST_MAX).collect()
}

/// The page as things are now.
async fn look(
    session: &Arc<dyn SessionHandle>,
    past: &[Arc<Moment>],
    found: Arc<Vec<Found>>,
) -> Screen {
    let live = live::of(session.as_ref());
    let mut runs = Vec::new();
    let mut heard = BTreeMap::new();
    let number = live.as_ref().map(|live| live.number);
    if let Some(live) = live {
        let moment = live.moment();
        let working = moment.run.working().into_iter();
        let agents = working.filter_map(|work| Some((work, live.agent(work)?)));
        let said = agents.map(|(work, agent)| async move { (work, last_lines(&*agent).await) });
        heard = join_all(said).await.into_iter().collect();
        runs.push(Arc::new(moment));
    }
    // One of them goes on again.
    let past = past.iter().filter(|it| Some(it.stored.number) != number);
    runs.extend(past.cloned());
    let session = Arc::clone(session);
    let redact: Arc<Redact> = Arc::new(move |text: &str| session.redact_text(text));
    Screen::new(runs, found, heard, redact)
}

/// What an agent did last, a line for each command and the lines that it said.
pub(crate) async fn last_lines(agent: &dyn ChildHandle) -> String {
    let Ok(page) = agent.history(u64::MAX, EVENTS).await else {
        return String::new();
    };
    let mut transcript = Transcript::new();
    for event in &page.events {
        transcript.apply(&event.payload);
    }
    let mut lines = Vec::new();
    for entry in transcript.entries() {
        if matches!(entry.message, Message::Assistant { .. }) {
            lines.extend(entry.message.text().lines().map(str::to_owned));
            lines.extend(entry.message.tool_calls().iter().map(command));
        }
    }
    let from = lines.len().saturating_sub(4 * PREVIEW_LINES);
    end_of(&lines[from..].join("\n"))
}

fn command(call: &ToolCall) -> String {
    let arguments = serde_json::from_str::<Value>(&call.arguments_raw).ok();
    let line = arguments
        .as_ref()
        .and_then(|it| it.get("command")?.as_str());
    match line {
        Some(line) => format!("$ {}", show::brief(line, 200)),
        None => call.name.clone(),
    }
}

impl<'a> Up<'a> {
    async fn new(
        workflows: &'a Workflows,
        services: &'a dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Self {
        let past = past(session.as_ref());
        let found = Arc::new(workflows.list().found);
        let screen = look(&session, &past, Arc::clone(&found)).await;
        Self {
            workflows,
            services,
            session,
            past,
            found: (found, Instant::now()),
            screen,
        }
    }

    /// Look again. Says whether there is something new to show.
    async fn refresh(&mut self) -> bool {
        if self.found.1.elapsed() >= REREAD {
            self.found = (Arc::new(self.workflows.list().found), Instant::now());
        }
        let found = Arc::clone(&self.found.0);
        let screen = look(&self.session, &self.past, found).await;
        let differs = self.screen.differs(&screen);
        self.screen = screen;
        differs
    }

    /// What to draw for the row that the person is on: its run or its workflow, or the
    /// newest run.
    fn drawn(&self, row: &str) -> Option<Drawn> {
        if let Some(workflow) = self.screen.workflow_of(row) {
            return Some(Drawn::Workflow(Box::new(workflow.clone())));
        }
        let (moment, _) = self.screen.run_of(row).or_else(|| {
            let newest = self.screen.runs.first()?;
            Some((newest, None))
        })?;
        Some(Drawn::Run(moment.stored.number, None))
    }

    /// The page of a diagram, and whether it is folded.
    fn chart(&self, drawn: &Drawn) -> Option<(String, Diagram, bool)> {
        match drawn {
            Drawn::Workflow(workflow) => {
                Some((title(workflow), self.screen.outline(workflow), true))
            }
            Drawn::Run(number, folds) => {
                let mut runs = self.screen.runs.iter();
                let moment = runs.find(|moment| moment.stored.number == *number)?;
                let (diagram, folds) = self.screen.chart(moment, *folds);
                Some((title(moment.run.workflow()), diagram, folds))
            }
        }
    }

    /// Show a diagram until the person closes it.
    ///
    /// # Errors
    ///
    /// The diagram as text, when the surface has no pages.
    async fn diagram(&mut self, mut drawn: Drawn) -> std::result::Result<(), String> {
        let Some((title, diagram, mut folded)) = self.chart(&drawn) else {
            return Ok(());
        };
        let text = diagram.mermaid();
        let opened = self.services.open_page(Page::diagram(title, diagram)).await;
        let page = opened.map_err(|_| text)?;
        let mut tick = ticks();
        loop {
            let act = tokio::select! {
                act = page.next() => match act {
                    Some(act) => Some(act),
                    None => return Ok(()),
                },
                _ = tick.tick() => None,
            };
            let is_asked = act.is_some();
            if let Some(act) = act {
                match (act.action.as_str(), &mut drawn) {
                    (FOLD, Drawn::Run(_, folds)) => *folds = Some(!folded),
                    (DEFINITION, drawn) => {
                        let row = act.row().filter(|row| self.screen.run_of(row).is_some());
                        let row = row.map_or_else(|| drawn.row(), str::to_owned);
                        self.definition(&*page, &row).await;
                    }
                    _ => self.does(&*page, &act).await,
                }
            }
            if (self.refresh().await || is_asked)
                && let Some((title, diagram, folds)) = self.chart(&drawn)
            {
                // Folded or not, it is another diagram, which opens where it matters.
                let start = match folds == folded {
                    true => 0,
                    false => diagram.start,
                };
                folded = folds;
                page.show(Page::diagram(title, diagram.with_start(start)));
            }
        }
    }

    /// Show the files of what the person is on until they close them.
    async fn definition(&self, page: &dyn OpenPage, row: &str) {
        let shown = match self.files(row) {
            Ok(None) => return,
            Ok(Some(files)) => self.services.page(files.page()).await,
            Err(error) => Err(error),
        };
        if let Err(error) = shown {
            page.say(&self.session.redact_text(error.message()));
        }
    }

    /// The files of the run or the workflow that a row is of, or of the newest run.
    fn files(&self, row: &str) -> Result<Option<Files>> {
        let unread = |error: std::io::Error| Error::Invalid(error.to_string());
        let redact = Arc::clone(&self.screen.redact);
        if let Some(found) = self.screen.found_of(row) {
            let workflow = found.read.as_ref().ok();
            let files = self.workflows.files(&found.at, workflow).map_err(unread)?;
            return Ok(Some(Files::new(&found.name, files, None, redact)));
        }
        let newest = || Some((&**self.screen.runs.first()?, None));
        let Some((moment, work)) = self.screen.run_of(row).or_else(newest) else {
            return Ok(None);
        };
        let Some(runs) = runs_of(self.session.as_ref()) else {
            return Ok(None);
        };
        // What it runs by, also when the workflow has changed since.
        let folder = store::folder(
            &runs.join(moment.stored.number.to_string()),
            moment.stored.copy,
        );
        let at = Place::of_run(&folder).map_err(unread)?;
        let workflow = moment.run.workflow();
        let files = self.workflows.files(&at, Some(workflow)).map_err(unread)?;
        let line = work.map(|work| moment.run.step(work).line as usize);
        Ok(Some(Files::new(&workflow.name, files, line, redact)))
    }

    async fn does(&mut self, page: &dyn OpenPage, act: &PageAct) {
        let row = act.row().unwrap_or_default();
        let done = match act.action.as_str() {
            OPEN => self.open(row).await,
            REDO => self.repair(row, WorkflowRepair::Redo),
            SKIP => self.repair(row, WorkflowRepair::Skip),
            STOP => self.stop(page).await,
            RESUME => self.resume().await,
            _ => return,
        };
        if matches!(act.action.as_str(), STOP | RESUME) {
            self.past = past(self.session.as_ref());
        }
        let said = done.unwrap_or_else(|error| self.session.redact_text(error.message()));
        if !said.is_empty() {
            page.say(&said);
        }
    }

    /// Show the conversation of the agent that worked on a step.
    async fn open(&self, row: &str) -> Result<String> {
        let Some((moment, work)) = self.screen.work_of(row) else {
            return Ok(String::new());
        };
        let told = moment.stored.steps.get(&work);
        let Some(agent) = told.and_then(|told| told.agent.as_deref()) else {
            // A command. In a list its output is behind the row, and here it is a page.
            let page = self.screen.output_page(moment, work);
            self.services.page(page).await?;
            return Ok(String::new());
        };
        let agent = match self.session.agent(agent).await? {
            Some(agent) => agent.info().await.session_id,
            None => return Ok("This agent is not in the session any more".to_owned()),
        };
        match agent {
            Some(agent) => self.services.show_agent(&agent).await?,
            None => return Ok("This agent has not begun yet".to_owned()),
        }
        Ok(String::new())
    }

    fn repair(&self, row: &str, how: WorkflowRepair) -> Result<String> {
        let Some((moment, work)) = self.screen.work_of(row) else {
            return Ok(String::new());
        };
        let step = moment.run.name(work);
        let live = current(self.session.as_ref())?;
        live.repair(&step, how)?;
        Ok(match how {
            WorkflowRepair::Redo => format!("{} runs again", show::shown(&step)),
            _ => format!("Skipped {}", show::shown(&step)),
        })
    }

    async fn resume(&self) -> Result<String> {
        self.workflows
            .resume(Arc::clone(&self.session) as _, true)
            .await?;
        Ok("The workflow goes on".to_owned())
    }

    async fn stop(&self, page: &dyn OpenPage) -> Result<String> {
        let live = current(self.session.as_ref()).ok();
        let question = PageQuestion::new("Stop the workflow?")
            .with_text(vec![PagePart::note(
                "This stops the whole run, with every agent and command in it.",
            )])
            .with_choices(vec![
                PageChoice::new("Keep it running"),
                PageChoice::new("Stop the run"),
            ]);
        if page.ask(question).await != Some(PageAnswer::Chosen(1)) {
            return Ok(String::new());
        }
        page.say("Stopping the workflow");
        // It can have ended while the question was up, or another one can have started.
        if live.is_some_and(|live| live.is_over()) {
            return Ok("The workflow ended by itself".to_owned());
        }
        self.workflows.stop(self.session.as_ref(), true).await?;
        Ok("Stopped the workflow".to_owned())
    }
}
