//! One pass: a session is read, and what it teaches becomes changes to memories.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_plugin_sdk::{
    AgentSources, ContextSources, GitHubReader, HookSources, KnownServer, KnownWorkflow,
    McpSources, Memories, MemoryEdit, MemoryMade, MemoryNeed, MemoryProblem, MemoryStore, ModelRef,
    NoDraft, OwnChoice, OwnModel, OwnRequest, PastPart, PastSession, PastSessions, PastWhat,
    ReplyEnd, ServiceHandle, SessionCtx, SessionId, SessionMemory, SessionOps, SkillSources,
    WorkflowSources,
};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::again::{self, Rule};
use crate::always;
use crate::by_hand::{self, Came, Noted, Plan, Time, Written};
use crate::helpers::{self, Defines};
use crate::jobs::{self, Skills};
use crate::kept::{About, Did, Kept, Outcome, Pass, Shown, now};
use crate::observe::{self, Lesson};
use crate::outside::{self, Became};
use crate::settings::{Change, Has, Settings};
use crate::suggest::{self, Does, Offered, Project, Suggestion};
use crate::text::Text;
use crate::upkeep::{self, Looked, Over, WEEK};
use crate::write::{self, Asks, Kind};

/// What the requests are for, in the reports of what was used.
const PURPOSE: &str = "reflection";
/// The most tokens of an answer, with what the model thinks before it.
const ANSWER: u64 = 8_192;
/// The bytes of evidence that a second call has at most, but for a rare session.
const EVIDENCE: usize = 16 * 1024;
/// The most tokens of a session that are read. More would cost much and is read badly.
const SESSION: u64 = 200_000;
/// The same for a model whose window is not known.
const SESSION_UNKNOWN: u64 = 80_000;
/// The most memories that a pass changes, as for a session.
const MOST_CHANGES: usize = 20;

/// What the sessions of this process share.
#[derive(Debug, Default)]
pub(crate) struct Hub {
    inner: Mutex<Inner>,
    changed: watch::Sender<u64>,
}

#[derive(Debug, Default)]
pub(crate) struct Inner {
    running: Option<Running>,
    /// Why the last round read less than there was.
    pub(crate) held: Option<String>,
    /// The plugin as it was set up last.
    pub(crate) latest: Option<Arc<Reflection>>,
    /// The plugin as each open session has it now, which a reload replaces.
    pub(crate) open: HashMap<SessionId, Arc<Reflection>>,
    /// The sessions that rounds are timed for, each as it was opened last.
    pub(crate) timed: HashMap<SessionId, SessionCtx>,
    /// When a session could not be read, so that it does not stand in the way of others.
    pub(crate) failed: HashMap<SessionId, Instant>,
    /// The sessions that their owner asked to have read, and that are not done.
    pub(crate) asked: HashSet<SessionId>,
}

/// What a look at the project's files is called where a session would be named.
pub(crate) const FILES: &str = "files";

/// How often a workflow is written, when the first one does not work.
const TRIES: u64 = 2;
/// The most plans of one kind that a pass takes from a session.
const MOST_PLANS: usize = 5;
const ONCE: &str = "you directed it by hand only once so far";
const DID_ONCE: &str = "such a job came up only once so far";
const HELPED_ONCE: &str = "you asked for such an agent only once so far";
const LATER: &str = "another one from the same session came first";

/// The pass that runs in this process.
#[derive(Clone, Debug)]
pub(crate) struct Running {
    pub(crate) session: SessionId,
    pub(crate) title: String,
    pub(crate) doing: &'static str,
}

impl Hub {
    pub(crate) fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn running(&self) -> Option<Running> {
        self.lock().running.clone()
    }

    pub(crate) fn show(&self, running: Running) {
        self.change(|now| *now = Some(running));
    }

    /// Hears when a pass gets on or ends.
    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// Have the rounds go by what `reflection` says now.
    pub(crate) fn put(&self, session: SessionId, reflection: Arc<Reflection>) {
        self.lock().open.insert(session, reflection);
        self.changed.send_modify(|count| *count += 1);
    }

    /// The session has ended, or the plugin is off in it.
    pub(crate) fn gone(&self, session: &SessionId) {
        self.lock().open.remove(session);
        self.changed.send_modify(|count| *count += 1);
    }

    fn change(&self, change: impl FnOnce(&mut Option<Running>)) {
        change(&mut self.lock().running);
        self.changed.send_modify(|count| *count += 1);
    }
}

/// Shows a pass as running until it is dropped, also when the pass is cut off.
struct Shows<'a>(&'a Hub);

impl<'a> Shows<'a> {
    fn new(hub: &'a Hub, session: &PastSession) -> Self {
        let running = Running {
            session: session.id.clone(),
            title: title(session),
            doing: "looks for lessons",
        };
        hub.show(running);
        Self(hub)
    }

    fn files(hub: &'a Hub) -> Self {
        hub.show(Running {
            session: SessionId::from(FILES),
            title: "Project instructions".to_owned(),
            doing: "looks them over",
        });
        Self(hub)
    }

    fn doing(&self, doing: &'static str) {
        self.0.change(|running| {
            if let Some(running) = running {
                running.doing = doing;
            }
        });
    }
}

impl Drop for Shows<'_> {
    fn drop(&mut self) {
        self.0.change(|running| *running = None);
    }
}

/// The plugin in one session.
#[derive(Debug)]
pub(crate) struct Reflection {
    pub(crate) kept: Kept,
    /// What the project is known as, whichever of its folders is open.
    pub(crate) project: String,
    pub(crate) settings: Settings,
    pub(crate) memories: ServiceHandle<dyn MemoryStore>,
    /// The top of the checkout that is open.
    pub(crate) root: Option<PathBuf>,
    pub(crate) context: ServiceHandle<dyn ContextSources>,
    pub(crate) workflows: ServiceHandle<dyn WorkflowSources>,
    pub(crate) agents: ServiceHandle<dyn AgentSources>,
    pub(crate) skills: ServiceHandle<dyn SkillSources>,
    pub(crate) hooks: ServiceHandle<dyn HookSources>,
    pub(crate) servers: ServiceHandle<dyn McpSources>,
    pub(crate) github: ServiceHandle<dyn GitHubReader>,
    pub(crate) hub: Arc<Hub>,
}

/// Why a session was not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NotRead {
    /// It holds nothing that could teach something.
    Nothing,
    /// The model has no known price, so the day's limit could not hold.
    NoPrice(String),
    /// What is left for today is not enough.
    Limit,
    /// The model answered, and with nothing that could be used.
    NoUse,
    Failed(String),
}

impl fmt::Display for NotRead {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Nothing => out.write_str("there is nothing new in it"),
            Self::NoPrice(model) => write!(
                out,
                "the price of {model} is not known, so the daily limit could not hold"
            ),
            Self::Limit => out.write_str("the rest of the daily limit is not enough"),
            Self::NoUse => out.write_str("the model gave no clear answer"),
            Self::Failed(why) => out.write_str(why),
        }
    }
}

/// Whether nothing can have been paid for a request that ended with `error`: it did not leave,
/// or came back refused. One that was cut off may still have been answered.
fn was_not_billed(error: &servo_agent_plugin_sdk::Error) -> bool {
    use servo_agent_plugin_sdk::Error;
    matches!(
        error,
        Error::Connect(_) | Error::Status { .. } | Error::Invalid(_) | Error::Secret { .. }
    )
}

fn failed(error: impl fmt::Display) -> NotRead {
    NotRead::Failed(error.to_string())
}

/// What a session is called where it has no better name.
pub(crate) fn title(session: &PastSession) -> String {
    let title = session.title.as_deref().map(|title| crate::line(title, 80));
    title
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| match session.is_this {
            true => "This session".to_owned(),
            false => session.id.to_string(),
        })
}

/// When `session` was last used, in seconds since the epoch.
fn used(session: &PastSession) -> i64 {
    let at = session.updated_at.parse::<jiff::Timestamp>();
    at.map_or_else(|_| now(), |at| at.as_second())
}

fn named(model: &ModelRef) -> String {
    format!("{}/{}", model.provider, model.model)
}

fn room(model: &dyn OwnModel) -> u64 {
    match model.context_window() {
        // A count of tokens is a guess, so not to the brim.
        Some(window) => (window * 7 / 10).saturating_sub(ANSWER).min(SESSION),
        None => SESSION_UNKNOWN,
    }
}

/// The session that a pass reads, with the others.
struct Reads<'a> {
    sessions: &'a dyn PastSessions,
    past: &'a PastSession,
    text: &'a Text,
}

/// What a pass looks for besides lessons.
struct Looks {
    flows: Option<Flows>,
    defines: Option<Defines>,
    skills: Option<Skills>,
    /// The MCP servers, when something outside the project may be corrected.
    servers: Option<Vec<KnownServer>>,
    /// What was written down before the session, when it could come up again.
    rules: Vec<Rule>,
}

fn observing(
    text: &Text,
    memories: &Memories,
    start: &[SessionMemory],
    noted: &[Noted],
    looks: &Looks,
) -> OwnRequest {
    let (flows, helpers) = (looks.flows.as_ref(), looks.defines.is_some());
    let outside = looks.servers.is_some();
    let plans = flows.map(|flows| &*flows.there);
    let mut input = observe::input(text, memories, start, noted, plans, helpers);
    if looks.skills.is_some() {
        input["jobs_before"] = observe::before(noted, Came::Job);
    }
    let again = !looks.rules.is_empty();
    if again {
        input["rules"] = again::input(&looks.rules);
    }
    let mut instructions = observe::INSTRUCTIONS.to_owned();
    for (is_on, more) in [
        (flows.is_some() || helpers, by_hand::TOLD),
        (flows.is_some(), by_hand::LOOKS),
        (helpers, helpers::LOOKS),
        (looks.skills.is_some(), jobs::LOOKS),
        (outside, outside::LOOKS),
        (again, again::LOOKS),
    ] {
        instructions.push_str(if is_on { more } else { "" });
    }
    let more = [
        (flows.is_some(), "by_hand", by_hand::seen_schema()),
        (helpers, "helpers", helpers::seen_schema()),
        (looks.skills.is_some(), "jobs", jobs::seen_schema()),
        (outside, "outside", outside::seen_schema()),
        (again, "again", again::seen_schema()),
    ];
    let more = more.into_iter().filter(|(is_on, ..)| *is_on);
    let more = more.map(|(_, name, items)| (name, items)).collect();
    OwnRequest::new(PURPOSE, instructions, input.to_string())
        .with_schema(Some(observe::schema(more)))
        .with_max_output_tokens(ANSWER)
}

fn placing(input: String) -> OwnRequest {
    OwnRequest::new(PURPOSE, suggest::INSTRUCTIONS, input)
        .with_schema(Some(suggest::schema()))
        .with_max_output_tokens(ANSWER)
}

fn looking_over(hooks: bool, input: String) -> OwnRequest {
    let more = if hooks { upkeep::COULD_RUN } else { "" };
    OwnRequest::new(PURPOSE, format!("{}{more}", upkeep::INSTRUCTIONS), input)
        .with_schema(Some(upkeep::schema(hooks)))
        .with_max_output_tokens(ANSWER)
}

fn writing(kind: Kind, asks: Asks, input: String) -> OwnRequest {
    OwnRequest::new(PURPOSE, kind.instructions(asks), input)
        .with_schema(Some(kind.schema(asks)))
        .with_max_output_tokens(ANSWER)
}

/// The workflows of the project.
struct Flows {
    sources: Arc<dyn WorkflowSources>,
    there: Vec<KnownWorkflow>,
}

fn flowing(sources: &dyn WorkflowSources, input: String) -> OwnRequest {
    let instructions = format!("{}{}", by_hand::INSTRUCTIONS, sources.guide());
    OwnRequest::new(PURPOSE, instructions, input)
        .with_schema(Some(by_hand::schema()))
        .with_max_output_tokens(ANSWER)
}

fn defining(input: String) -> OwnRequest {
    OwnRequest::new(PURPOSE, helpers::INSTRUCTIONS, input)
        .with_schema(Some(helpers::schema()))
        .with_max_output_tokens(ANSWER)
}

fn skilling(input: String) -> OwnRequest {
    OwnRequest::new(PURPOSE, jobs::INSTRUCTIONS, input)
        .with_schema(Some(jobs::schema()))
        .with_max_output_tokens(ANSWER)
}

fn correcting(input: String) -> OwnRequest {
    OwnRequest::new(PURPOSE, outside::INSTRUCTIONS, input)
        .with_schema(Some(outside::schema()))
        .with_max_output_tokens(ANSWER)
}

/// The most that a whole pass costs that starts with `first`. `None` without a known price.
fn most(model: &dyn OwnModel, first: &OwnRequest, asks: Asks, looks: &Looks) -> Option<u64> {
    let evidence = "x".repeat(EVIDENCE);
    let later = Kind::ALL.map(|kind| {
        let more = match kind {
            Kind::Said if asks.hooks => "x".repeat(always::ROOM),
            _ => String::new(),
        };
        model.most(&writing(kind, asks, format!("{evidence}{more}")))
    });
    let later: Option<u64> = later.into_iter().sum();
    let places = match asks.everybody {
        true => model.most(&placing("x".repeat(EVIDENCE + suggest::CONTEXT)))?,
        false => 0,
    };
    let flow = match &looks.flows {
        Some(flows) => {
            let input = "x".repeat(by_hand::EVIDENCE + by_hand::THERE);
            model.most(&flowing(flows.sources.as_ref(), input))? * TRIES
        }
        None => 0,
    };
    let define = match &looks.defines {
        Some(_) => {
            let input = "x".repeat(helpers::EVIDENCE + by_hand::THERE);
            model.most(&defining(input))? * TRIES
        }
        None => 0,
    };
    let skill = match &looks.skills {
        Some(_) => {
            let input = "x".repeat(jobs::EVIDENCE + by_hand::THERE);
            model.most(&skilling(input))? * TRIES
        }
        None => 0,
    };
    let correct = match &looks.servers {
        Some(_) => {
            let many = u64::try_from(outside::MOST).unwrap_or(u64::MAX);
            model.most(&correcting("x".repeat(EVIDENCE)))? * many
        }
        None => 0,
    };
    Some(model.most(first)? + later? + places + flow + define + skill + correct)
}

/// What a session's lessons became.
#[derive(Default)]
struct Sorted {
    /// Those that are for a memory.
    notes: Vec<Outcome>,
    suggested: Vec<(Suggestion, Offered)>,
    dropped: Vec<&'static str>,
}

impl Sorted {
    fn suggest(&mut self, session: &SessionId, does: Does, from: &Shown) {
        let suggestion = suggest::new(session.as_str(), self.suggested.len(), does, from);
        let offered = Offered {
            id: suggestion.id.clone(),
            says: suggestion.says(),
            from: from.clone(),
        };
        self.suggested.push((suggestion, offered));
    }
}

impl Reflection {
    pub(crate) fn may(&self, change: Change) -> bool {
        self.settings.changes.contains(&change)
    }

    /// The project's context files, when lines in them may be suggested.
    pub(crate) fn project(&self) -> Option<Project> {
        let sources = self.context.get();
        let sources = sources.filter(|_| self.may(Change::ContextFiles))?;
        let root = self.root.clone()?;
        Some(Project { root, sources })
    }

    fn asks(&self) -> Asks {
        Asks {
            everybody: self.project().is_some(),
            stops: self.may(Change::Permissions),
            hooks: self.may(Change::Hooks) && self.hooks.get().is_some(),
        }
    }

    /// The suggestions that there are, of the kinds that are on. There are none to show while
    /// they cannot be read.
    pub(crate) fn suggestions(&self) -> Vec<Suggestion> {
        let mut there = self.kept.suggestions(&self.project).unwrap_or_default();
        let has = Has {
            workflows: self.workflows.get().is_some(),
            agents: self.agents.get().is_some(),
            skills: self.skills.get().is_some(),
            hooks: self.hooks.get().is_some(),
            servers: self.servers.get().is_some(),
        };
        there.retain(|one| self.settings.shows(one, &has));
        there
    }

    /// What is needed to suggest a workflow, when that may be done.
    async fn flows(&self) -> Result<Option<Flows>, NotRead> {
        let sources = self.workflows.get();
        let sources = sources.filter(|_| self.may(Change::Workflows) && self.root.is_some());
        let Some(sources) = sources else {
            return Ok(None);
        };
        let read = tokio::task::spawn_blocking(move || Flows {
            there: sources.find(),
            sources,
        });
        Ok(Some(read.await.map_err(failed)?))
    }

    /// What is needed to suggest an agent definition, when that may be done.
    async fn defines(&self) -> Result<Option<Defines>, NotRead> {
        let sources = self.agents.get().filter(|_| self.may(Change::Agents));
        let (Some(sources), Some(root)) = (sources, self.root.clone()) else {
            return Ok(None);
        };
        let read = tokio::task::spawn_blocking(move || {
            Some(Defines {
                there: sources.find(),
                folder: sources.folder()?,
                root,
                sources,
            })
        });
        read.await.map_err(failed)
    }

    /// What is needed to suggest a skill, when that may be done.
    async fn skills(&self) -> Result<Option<Skills>, NotRead> {
        let sources = self.skills.get().filter(|_| self.may(Change::Skills));
        let (Some(sources), Some(root)) = (sources, self.root.clone()) else {
            return Ok(None);
        };
        let read = tokio::task::spawn_blocking(move || {
            Some(Skills {
                there: sources.find(),
                folder: sources.folder()?,
                root,
                sources,
            })
        });
        read.await.map_err(failed)
    }

    /// The MCP servers, when something that one gave may be corrected.
    async fn servers(&self) -> Result<Option<Vec<KnownServer>>, NotRead> {
        let sources = self.servers.get().filter(|_| self.may(Change::Outside));
        let Some(sources) = sources else {
            return Ok(None);
        };
        let read = tokio::task::spawn_blocking(move || sources.find());
        read.await.map(Some).map_err(failed)
    }

    /// What was written down before `past` started and could have come up in it again.
    async fn rules(
        &self,
        past: &PastSession,
        memories: &Memories,
        start: &[SessionMemory],
    ) -> Result<Vec<Rule>, NotRead> {
        let started = past.started_at.as_deref();
        let started = started.and_then(|at| at.parse::<jiff::Timestamp>().ok());
        let mut rules = Vec::new();
        if let (Some(project), Some(started)) = (self.project(), started) {
            let there = self.kept.suggestions(&self.project).map_err(failed)?;
            let find = move || again::accepted(&project, &there, started.as_second());
            let found = tokio::task::spawn_blocking(find).await;
            rules = found.map_err(failed)?;
        }
        // Of a memory only a rule comes.
        if self.may(Change::Permissions) {
            rules.extend(again::listed(memories, start));
        }
        Ok(rules)
    }

    /// What came up once in this project.
    async fn noted(&self) -> Result<Vec<Noted>, NotRead> {
        let (kept, project) = (self.kept.clone(), self.project.clone());
        let read = tokio::task::spawn_blocking(move || kept.noted(&project));
        read.await.map_err(failed)?.map_err(failed)
    }

    /// Settle what each of `outcomes` becomes: a rule, a hook, a memory, or a line in the context
    /// files, which are given apart.
    fn sort(&self, session: &SessionId, outcomes: Vec<Outcome>) -> (Sorted, Vec<Outcome>) {
        let (mut sorted, mut lines) = (Sorted::default(), Vec::new());
        let has_files = self.project().is_some();
        let hooks = self.hooks.get().map(|sources| sources.find());
        let hooks = hooks.unwrap_or_default();
        for outcome in outcomes {
            let rule = suggest::rule_of(&outcome);
            let rule = rule.filter(|_| self.may(Change::Permissions) && suggest::is_new(&outcome));
            let everybody = has_files && suggest::is_for_everybody(&outcome);
            match (rule, &outcome.runs) {
                (Some(rule), _) => sorted.suggest(session, rule, &outcome.from),
                (None, Some(command)) => {
                    let runs = always::hook_of(command);
                    match runs.is_ok_and(|hook| hooks.contains(&hook)) {
                        true => sorted.dropped.push("a hook runs it already"),
                        false => {
                            let command = command.clone();
                            let hook = Does::Hook {
                                command,
                                from: None,
                            };
                            sorted.suggest(session, hook, &outcome.from);
                        }
                    }
                }
                _ if everybody => lines.push(outcome),
                _ => sorted.notes.push(outcome),
            }
        }
        (sorted, lines)
    }

    /// The question where `lines` go. `None` without any.
    async fn placing(&self, lines: &[Outcome]) -> Result<Option<OwnRequest>, NotRead> {
        let Some(project) = self.project().filter(|_| !lines.is_empty()) else {
            return Ok(None);
        };
        let texts: Vec<String> = lines.iter().map(suggest::line_of).collect();
        let input = tokio::task::spawn_blocking(move || project.input(&texts));
        Ok(Some(placing(input.await.map_err(failed)?)))
    }

    /// Put `lines` where `said` says.
    async fn place(
        &self,
        session: &SessionId,
        lines: Vec<Outcome>,
        said: String,
        sorted: &mut Sorted,
    ) -> Result<(), NotRead> {
        let Some(project) = self.project() else {
            return Ok(());
        };
        let texts: Vec<String> = lines.iter().map(suggest::line_of).collect();
        let placed = tokio::task::spawn_blocking(move || {
            let place = |place: Result<Does, &'static str>| {
                let does = place?;
                match project.drafts(&does) {
                    Err(NoDraft::Said) => Err(suggest::SAID),
                    // One that no file can take is still a memory.
                    drafts => Ok(drafts.is_ok().then_some(does)),
                }
            };
            let places = project.places(&said, &texts)?;
            Some(places.into_iter().map(place).collect::<Vec<_>>())
        });
        let placed = placed.await.map_err(failed)?.ok_or(NotRead::NoUse)?;
        for (outcome, place) in lines.into_iter().zip(placed) {
            match place {
                Ok(Some(does)) => sorted.suggest(session, does, &outcome.from),
                Ok(None) => sorted.notes.push(outcome),
                Err(why) => sorted.dropped.push(why),
            }
        }
        Ok(())
    }

    /// What of `plan` counts: each time that it was directed, the one in `text` last, and the
    /// day of each. Else why it has to wait, and then it is noted: it came up once only, or it
    /// does not have its turn, because one of each kind is written in a pass.
    async fn times(
        &self,
        reads: &Reads<'_>,
        plan: &Plan,
        has_turn: bool,
        noted: &mut Vec<Noted>,
    ) -> Result<Result<Vec<(Time, i64)>, &'static str>, NotRead> {
        let Reads {
            sessions,
            past,
            text,
        } = *reads;
        let same = plan.before.as_ref();
        let same = same.and_then(|id| {
            let is_it = |one: &Noted| one.id == *id && one.came == plan.came;
            noted.iter().position(is_it)
        });
        let before = same.map(|at| noted.remove(at));
        let mut times = Vec::new();
        if let Some(before) = &before {
            let is_same = before.session == past.id.as_str();
            let is_told = |n: &u64| plan.times.iter().flatten().any(|it| it == n);
            let id = SessionId::from(before.session.as_str());
            if is_same && before.messages.iter().any(is_told) {
                // The same time, seen again.
            } else if let Ok(read) = sessions.read(&id).await {
                let text = Text::new(read, u64::MAX, 0);
                let time = match plan.came {
                    Came::Job => Time::ran(&text, &before.messages),
                    _ => Time::of(&text, &before.messages),
                };
                if !time.said.is_empty() || !time.commands.is_empty() {
                    times.push((time, before.at));
                }
            }
        }
        let last = used(past);
        for messages in &plan.times {
            let time = match plan.came {
                Came::Job => Time::ran(text, messages),
                _ => Time::of(text, messages),
            };
            times.push((time, last));
        }
        if plan.came == Came::Job
            && let Some(last) = times.pop()
        {
            // The same name is not enough.
            times.retain(|(time, _)| jobs::is_same(time, &last.0));
            times.push(last);
        }
        let is_enough = plan.has_rounds || times.len() > 1;
        let (kind, once) = match plan.came {
            Came::Directed => ("", ONCE),
            Came::Helper => ("-helper", HELPED_ONCE),
            Came::Job => ("-job", DID_ONCE),
        };
        let has_to_wait = !(is_enough && has_turn);
        if has_to_wait && let Some(messages) = plan.times.last() {
            let id = format!("{}-{}{kind}", past.id, messages[0]);
            // The same time, noted by an earlier pass.
            noted.retain(|one| one.id != id);
            noted.push(Noted {
                id,
                what: plan.what.clone(),
                session: past.id.to_string(),
                messages: messages.clone(),
                at: last,
                came: plan.came,
            });
        }
        let kept = self.kept.note(&self.project, noted.clone());
        kept.map_err(|error| failed(format!("the notebook could not be written: {error}")))?;
        Ok(match has_to_wait {
            false => Ok(times),
            true if is_enough => Err(LATER),
            true => Err(once),
        })
    }

    /// Keep `suggested`, but for what is there already or was declined.
    async fn keep_suggested(
        &self,
        suggested: Vec<(Suggestion, Offered)>,
        dropped: &mut Vec<&'static str>,
    ) -> Result<Vec<Offered>, NotRead> {
        if suggested.is_empty() {
            return Ok(Vec::new());
        }
        let kept = self.kept.change_suggestions(&self.project, |there| {
            let mut offered = Vec::new();
            for (suggestion, one) in suggested {
                match suggest::put(there, suggestion) {
                    Ok(()) => offered.push(one),
                    Err(why) => dropped.push(why),
                }
            }
            offered
        });
        let kept = kept.await;
        kept.map_err(|error| failed(format!("a suggestion could not be written down: {error}")))
    }

    /// The model that reads `past`. Its provider has had the text already, unless the owner
    /// named another.
    fn model(
        &self,
        session: &dyn SessionOps,
        past: &PastSession,
    ) -> Result<Arc<dyn OwnModel>, NotRead> {
        let choice = match (&self.settings.model, &past.model) {
            (Some(named), _) => OwnChoice::Named(named.clone()),
            (None, Some(model)) => OwnChoice::Beside(model.clone()),
            (None, None) => return Err(NotRead::Nothing),
        };
        session.own_model(&choice).map_err(failed)
    }

    /// Read `past` and make what it teaches into suggestions, and into changes to the memories in
    /// `store`, when there is one. Says whether a model was asked. Who calls this holds the lock.
    pub(crate) async fn read(
        &self,
        store: Option<&dyn MemoryStore>,
        session: &dyn SessionOps,
        past: &PastSession,
    ) -> Result<bool, NotRead> {
        let mut about = self.kept.about(&past.id).map_err(failed)?;
        if about.seen != past.updated_at {
            (about.seen, about.tries) = (past.updated_at.clone(), 0);
        }
        let done = self.pass(store, session, past, &about).await;
        let was_asked = done != Err(NotRead::Nothing);
        match done {
            Ok((pass, until)) => {
                about.tries = 0;
                about.until = until;
                about.passes.push(pass);
            }
            Err(NotRead::Nothing) => about.tries = 0,
            Err(NotRead::NoUse) => {
                about.tries += 1;
            }
            Err(why) => return Err(why),
        }
        let kept = self.kept.keep(&past.id, &mut about);
        kept.map_err(|error| {
            failed(format!(
                "what came of it could not be written down: {error}"
            ))
        })?;
        Ok(was_asked)
    }

    async fn pass(
        &self,
        store: Option<&dyn MemoryStore>,
        session: &dyn SessionOps,
        past: &PastSession,
        about: &About,
    ) -> Result<(Pass, u64), NotRead> {
        // Without the memory plugin there is no store, and the rest works.
        let writes = store.filter(|_| self.may(Change::Memory));
        // One for each session, however often it is read.
        let may_mark = writes.is_some() && about.passes.iter().all(|pass| pass.marked.is_none());
        let model = self.model(session, past)?;
        let model = model.as_ref();
        let sessions = session.past_sessions().map_err(failed)?;
        let mut text = sessions.read(&past.id).await.map_err(failed)?;
        let mut looks = Looks {
            flows: self.flows().await?,
            defines: self.defines().await?,
            skills: self.skills().await?,
            servers: self.servers().await?,
            rules: Vec::new(),
        };
        let mut noted = Vec::new();
        if looks.servers.is_none() {
            for part in &mut text.parts {
                if let PastWhat::Command(command) = &mut part.what {
                    command.given = None;
                }
            }
        }
        let reads_agents = looks.flows.is_some() || looks.defines.is_some();
        if reads_agents || looks.skills.is_some() {
            noted = self.noted().await?;
        }
        if !reads_agents {
            // What agents were told is read for nothing else.
            let is_told = |part: &PastPart| !matches!(part.what, PastWhat::Agent(_));
            text.parts.retain(is_told);
        }
        let until = text.until;
        let text = Text::new(text, room(model), about.until);
        if !text.is_worth_it() {
            return Err(NotRead::Nothing);
        }
        let memories = match store {
            Some(store) => store.read().await.map_err(failed)?,
            None => Memories::default(),
        };
        let there = self.kept.suggestions(&self.project).map_err(failed)?;
        let memories = suggest::with_known(&memories, &there);
        let mut asks = self.asks();
        let ran = match asks.hooks {
            true => always::candidates(&text),
            false => Vec::new(),
        };
        asks.hooks = !ran.is_empty();
        let start = match store {
            Some(store) => store.at_start(&past.id).await.map_err(failed)?,
            None => Vec::new(),
        };
        looks.rules = self.rules(past, &memories, &start).await?;
        let first = observing(&text, &memories, &start, &noted, &looks);
        let most = most(model, &first, asks, &looks);
        let most = most.ok_or_else(|| NotRead::NoPrice(named(&model.model())))?;
        if most > self.left()? {
            return Err(NotRead::Limit);
        }

        let shows = Shows::new(&self.hub, past);
        let mut cost = Some(0);
        let mut ask = async |request| {
            let (said, micros) = self.ask(model, request).await?;
            cost = cost.zip(micros).map(|(all, more)| all + more);
            Ok::<_, NotRead>(said)
        };
        let said = ask(first).await?;
        let mut checked = observe::check(&said, &text).ok_or(NotRead::NoUse)?;
        let mut dropped = checked.dropped;
        let mut corrected = Vec::new();
        if let Some(servers) = &looks.servers {
            let (found, more) = outside::check(&said, &text, servers);
            dropped.extend(more);
            for wrong in found {
                let said = ask(correcting(wrong.input())).await?;
                match wrong.read(&said, servers).ok_or(NotRead::NoUse)? {
                    Ok(became) => {
                        // It goes there, and is no lesson besides.
                        checked
                            .lessons
                            .retain(|lesson| !lesson.is_from(&wrong.quotes));
                        corrected.push((wrong, became));
                    }
                    Err(why) => dropped.push(why),
                }
            }
        }
        let (again, more) = again::check(&said, &text, &looks.rules);
        dropped.extend(more);
        let lines = again.iter().filter(|one| one.rule.file.is_some());
        for one in lines {
            // The files say it already.
            let asks_first = self.may(Change::Permissions) && one.stronger(0).is_some();
            if !asks.hooks || asks_first {
                checked
                    .lessons
                    .retain(|lesson| !lesson.is_from(&one.quotes));
                continue;
            }
            let lessons = checked.lessons.iter_mut();
            for lesson in lessons.filter(|lesson| lesson.is_from(&one.quotes)) {
                lesson.again = true;
            }
        }
        let needed = Needed::of(checked.lessons, &checked.used, &memories, &start);
        dropped.extend(needed.known.iter().map(|_| write::KNOWN));
        let Needed {
            lessons,
            needs,
            costly,
            ..
        } = needed;
        if let Some(store) = writes.filter(|_| !needs.is_empty()) {
            store.needed(&past.id, needs).await.map_err(failed)?;
        }
        shows.doing("checks and words them");

        let mut taken: BTreeSet<String> = memories
            .notes
            .iter()
            .map(|note| note.name.clone())
            .chain(memories.waiting.iter().map(|change| change.name.clone()))
            .collect();
        let mut wanted = Vec::new();
        for kind in Kind::ALL {
            let Some(input) = write::input(kind, &lessons, &memories, &ran) else {
                continue;
            };
            let said = ask(writing(kind, asks, input)).await?;
            let written = write::read(kind, &said, &lessons, &memories, &mut taken, &ran);
            let (outcomes, more) = written.ok_or(NotRead::NoUse)?;
            wanted.extend(outcomes);
            dropped.extend(more);
        }

        let (mut sorted, lines) = self.sort(&past.id, wanted);
        if let Some(request) = self.placing(&lines).await? {
            let said = ask(request).await?;
            self.place(&past.id, lines, said, &mut sorted).await?;
        }
        let on = used(past);
        for one in again.iter().filter(|_| self.may(Change::Permissions)) {
            if let Some((does, from)) = one.stronger(on) {
                sorted.suggest(&past.id, does, &from);
            }
        }
        for (wrong, became) in corrected {
            match became {
                Became::Fix(fix) => sorted.suggest(&past.id, Does::Correct(fix), &wrong.shown()),
                Became::Note(about, why) => {
                    let name = format!("{} {}", wrong.server(), wrong.item);
                    match write::noted(&name, &about, why, wrong.shown(), &mut taken) {
                        Ok(outcome) => sorted.notes.push(outcome),
                        Err(why) => sorted.dropped.push(why),
                    }
                }
            }
        }
        let reads = Reads {
            sessions: sessions.as_ref(),
            past,
            text: &text,
        };
        if let Some(flows) = &looks.flows {
            let (mut tries, mut is_written) = (0, false);
            for plan in by_hand::check(&said, &text).into_iter().take(MOST_PLANS) {
                let has_turn = !is_written && tries < TRIES;
                let times = self.times(&reads, &plan, has_turn, &mut noted);
                let times = match times.await? {
                    Ok(times) => times,
                    Err(why) => {
                        sorted.dropped.push(why);
                        continue;
                    }
                };
                let (times, days): (Vec<Time>, Vec<i64>) = times.into_iter().unzip();
                let evidence = by_hand::Evidence {
                    what: &plan.what,
                    times: &times,
                    there: &flows.there,
                    declined: crate::declined(&memories),
                };
                let sources = flows.sources.as_ref();
                let mut wrong: Option<(String, String)> = None;
                let flow = loop {
                    let was = wrong.as_ref().map(|(text, why)| (&**text, &**why));
                    let said = ask(flowing(sources, evidence.input(was))).await?;
                    tries += 1;
                    match evidence.read(sources, &said) {
                        Written::Flow(flow) => break Ok(flow),
                        Written::Nothing(why) => break Err(why),
                        Written::Wrong { .. } if tries == TRIES => {
                            break Err("the workflow for it does not work");
                        }
                        Written::Wrong { text, why } => wrong = Some((text, why)),
                    }
                };
                is_written = flow.is_ok();
                match (flow, times.last()) {
                    (Ok(flow), Some(last)) => {
                        let from = Shown::Directed {
                            what: plan.what.clone(),
                            days,
                            said: last.said.clone(),
                            agents: last.agents.len(),
                        };
                        sorted.suggest(&past.id, Does::Workflow(*flow), &from);
                    }
                    (Err(why), _) => sorted.dropped.push(why),
                    _ => {}
                }
            }
        }
        if let Some(defines) = &looks.defines {
            let (mut tries, mut is_written) = (0, false);
            for plan in helpers::check(&said, &text).into_iter().take(MOST_PLANS) {
                let has_turn = !is_written && tries < TRIES;
                let times = self.times(&reads, &plan, has_turn, &mut noted);
                let times = match times.await? {
                    Ok(times) => times,
                    Err(why) => {
                        sorted.dropped.push(why);
                        continue;
                    }
                };
                let (times, days): (Vec<Time>, Vec<i64>) = times.into_iter().unzip();
                let evidence = helpers::Evidence {
                    what: &plan.what,
                    times: &times,
                    there: &defines.there,
                    root: &defines.root,
                    folder: &defines.folder,
                    declined: crate::declined(&memories),
                };
                let mut wrong: Option<(String, String)> = None;
                let helper = loop {
                    let was = wrong.as_ref().map(|(text, why)| (&**text, &**why));
                    let said = ask(defining(evidence.input(was))).await?;
                    tries += 1;
                    match evidence.read(defines.sources.as_ref(), &said) {
                        helpers::Written::Helper(helper) => break Ok(helper),
                        helpers::Written::Nothing(why) => break Err(why),
                        helpers::Written::Wrong(_) if tries == TRIES => {
                            break Err("the agent definition for it does not work");
                        }
                        helpers::Written::Wrong(why) => wrong = Some((said, why)),
                    }
                };
                is_written = helper.is_ok();
                match (helper, times.last()) {
                    (Ok(helper), Some(last)) => {
                        let from = Shown::Asked {
                            what: plan.what.clone(),
                            days,
                            said: last.said.clone(),
                        };
                        sorted.suggest(&past.id, Does::Agent(*helper), &from);
                    }
                    (Err(why), _) => sorted.dropped.push(why),
                    _ => {}
                }
            }
        }
        if let Some(skills) = &looks.skills {
            let (mut tries, mut is_written) = (0, false);
            for plan in jobs::check(&said, &text).into_iter().take(MOST_PLANS) {
                let has_turn = !is_written && tries < TRIES;
                let times = self.times(&reads, &plan, has_turn, &mut noted);
                let times = match times.await? {
                    Ok(times) => times,
                    Err(why) => {
                        sorted.dropped.push(why);
                        continue;
                    }
                };
                let (times, days): (Vec<Time>, Vec<i64>) = times.into_iter().unzip();
                let evidence = jobs::Evidence {
                    what: &plan.what,
                    times: &times,
                    skills,
                    declined: crate::declined(&memories),
                };
                let mut wrong: Option<(String, String)> = None;
                let skill = loop {
                    let was = wrong.as_ref().map(|(text, why)| (&**text, &**why));
                    let said = ask(skilling(evidence.input(was))).await?;
                    tries += 1;
                    match evidence.read(&said) {
                        jobs::Written::Skill(skill) => break Ok(skill),
                        jobs::Written::Nothing(why) => break Err(why),
                        jobs::Written::Wrong(_) if tries == TRIES => {
                            break Err("the skill for it does not work");
                        }
                        jobs::Written::Wrong(why) => wrong = Some((said, why)),
                    }
                };
                is_written = skill.is_ok();
                match (skill, times.last()) {
                    (Ok(skill), Some(last)) => {
                        let from = Shown::Job {
                            what: plan.what.clone(),
                            days,
                            commands: last.commands.clone(),
                        };
                        sorted.suggest(&past.id, Does::Skill(*skill), &from);
                    }
                    (Err(why), _) => sorted.dropped.push(why),
                    _ => {}
                }
            }
        }
        let Sorted {
            notes,
            suggested,
            dropped: more,
        } = sorted;
        dropped.extend(more);
        let offered = self.keep_suggested(suggested, &mut dropped).await?;
        if again.iter().any(|one| one.rule.file.is_some()) {
            let kept = self.kept.change_suggestions(&self.project, |there| {
                for one in &again {
                    let line = there.iter_mut().find(|it| it.id == one.rule.id);
                    if let Some(line) = line {
                        line.repeated = Some(one.repeated(on));
                    }
                }
            });
            let kept = kept.await;
            kept.map_err(|error| failed(format!("a suggestion could not be kept: {error}")))?;
        }

        let mut outcomes = Vec::new();
        for mut outcome in notes.into_iter().take(MOST_CHANGES) {
            if outcome.did == Did::Theirs {
                outcomes.push(outcome);
                continue;
            }
            let Some(store) = writes else {
                dropped.push(match self.may(Change::Memory) {
                    true => "memory is off",
                    false => "memories are not among what it may change",
                });
                continue;
            };
            match edit(store, &past.id, &outcome).await {
                Ok(did) => {
                    outcome.did = did;
                    outcomes.push(outcome);
                }
                // What was changed before it is told of all the same.
                Err(MemoryProblem::Unreadable(why)) if outcomes.is_empty() => {
                    return Err(NotRead::Failed(why));
                }
                Err(problem) => dropped.push(why_not(&problem)),
            }
        }
        let made = outcomes
            .iter()
            .filter(|it| it.costly && it.did == Did::Made);
        let made = made.filter(|it| !it.removed).map(|it| it.name.clone());
        let mut marked = None;
        for name in costly.into_iter().chain(made) {
            if let Some(store) = writes.filter(|_| may_mark && marked.is_none())
                && store.mark(&name).await == Ok(true)
            {
                marked = Some(name);
            }
        }
        let pass = Pass {
            at: now(),
            model: named(&model.model()),
            cost_micros: cost,
            outcomes,
            offered,
            marked,
            dropped: counted(&dropped),
        };
        Ok((pass, until))
    }

    /// Look the project's context files over, when they changed since the last time and that was
    /// a week ago. Says whether a model was asked. Who calls this holds the lock.
    pub(crate) async fn look_over(
        &self,
        session: &dyn SessionOps,
        sessions: &[PastSession],
    ) -> Result<bool, NotRead> {
        let Some(project) = self.project() else {
            return Ok(false);
        };
        let last = self.kept.looked_over(&self.project).map_err(failed)?;
        let now = now();
        // A clock that was set back must not keep it waiting.
        if (0..WEEK).contains(&(now - last.at)) {
            return Ok(false);
        }
        let run = self.hooks.get().filter(|_| self.may(Change::Hooks));
        let run = run.map(|sources| sources.find_all());
        let over = tokio::task::spawn_blocking(move || Over::of(&project, run.as_deref()));
        let over = over.await.map_err(failed)?;
        let (at, before) = (now, last.clone());
        let is_new = last.read == 0 || last.digest != over.digest;
        let looked = Looked {
            at,
            digest: over.digest,
            long: over.long.clone(),
            ..last
        };
        let input = over.input().filter(|_| is_new);
        let Some(input) = input else {
            self.keep_looked(looked)?;
            return Ok(false);
        };
        // The one that works here has had these files already.
        let mut newest = sessions.iter().filter(|past| past.model.is_some());
        let beside = newest.clone().find(|past| past.is_this);
        let Some(past) = beside.or_else(|| newest.next()) else {
            return Ok(false);
        };
        let model = self.model(session, past)?;
        let _shows = Shows::files(&self.hub);
        let request = looking_over(over.has_commands(), input);
        let asked = self.ask(model.as_ref(), request).await;
        let found = asked.and_then(|(said, cost)| {
            let found = over.read(&said).ok_or(NotRead::NoUse)?;
            Ok((found, cost))
        });
        let (found, cost) = match found {
            Err(NotRead::NoUse) => {
                // The next try is as far away as any other look.
                self.keep_looked(Looked { at, ..before })?;
                return Err(NotRead::NoUse);
            }
            found => found?,
        };
        let suggested = found.into_iter().enumerate();
        let suggested = suggested.map(|(at, does)| suggest::of_files(at, does));
        let suggested: Vec<Suggestion> = suggested.collect();
        let offered = self.kept.change_suggestions(&self.project, |there| {
            let mut offered = Vec::new();
            for suggestion in suggested {
                let says = suggestion.says();
                if suggest::put(there, suggestion).is_ok() {
                    offered.push(says);
                }
            }
            offered
        });
        let offered = offered
            .await
            .map_err(|error| failed(format!("a suggestion could not be written down: {error}")))?;
        self.keep_looked(Looked {
            read: now,
            model: named(&model.model()),
            cost_micros: cost,
            offered,
            ..looked
        })?;
        Ok(true)
    }

    fn keep_looked(&self, looked: Looked) -> Result<(), NotRead> {
        let kept = self.kept.look_over(&self.project, looked);
        kept.map_err(|error| {
            failed(format!(
                "what came of it could not be written down: {error}"
            ))
        })
    }

    /// What today's limit has left.
    fn left(&self) -> Result<u64, NotRead> {
        let limit = self.settings.day_micros;
        let spent = self.kept.spent().map_err(failed)?;
        Ok(limit.saturating_sub(spent))
    }

    /// Ask `model`, within what is left for today. Gives the answer and what it cost.
    async fn ask(
        &self,
        model: &dyn OwnModel,
        request: OwnRequest,
    ) -> Result<(String, Option<u64>), NotRead> {
        let unkept = |error| failed(format!("what it costs could not be written down: {error}"));
        let most = model.most(&request);
        let most = most.ok_or_else(|| NotRead::NoPrice(named(&model.model())))?;
        if most > self.left()? {
            return Err(NotRead::Limit);
        }
        // Taken before it is sent, so that one that is cut off counts too.
        self.kept.spend(most, 0).map_err(unkept)?;
        let reply = match model.ask(request).await {
            Ok(reply) => reply,
            Err(error) => {
                // An outage must not use up the day.
                if was_not_billed(&error) {
                    self.kept.spend(0, most).map_err(unkept)?;
                }
                return Err(failed(error));
            }
        };
        if let Some(cost) = reply.cost_micros {
            self.kept.spend(cost, most).map_err(unkept)?;
        }
        match reply.end {
            ReplyEnd::Complete => Ok((reply.text, reply.cost_micros)),
            _ => Err(NotRead::NoUse),
        }
    }

    /// Try again what had no room among the memories that wait, now that there may be some.
    /// Who calls this holds the lock.
    pub(crate) async fn make_room(&self, store: &dyn MemoryStore, sessions: &[PastSession]) {
        for session in sessions {
            let Ok(mut about) = self.kept.about(&session.id) else {
                continue;
            };
            let left = about.passes.iter_mut().flat_map(|pass| &mut pass.outcomes);
            let mut changed = false;
            let mut is_full = false;
            for outcome in left.filter(|outcome| outcome.did == Did::NoRoom) {
                match edit(store, &session.id, outcome).await {
                    Ok(Did::NoRoom) | Err(MemoryProblem::Unreadable(_)) => {
                        is_full = true;
                        break;
                    }
                    // One that no longer fits what the memory says is let go of.
                    done => outcome.did = done.unwrap_or(Did::Waits),
                }
                changed = true;
            }
            if changed && self.kept.keep(&session.id, &mut about).is_err() || is_full {
                return;
            }
        }
    }
}

/// Which notes a session needed, and the lessons that no note says yet.
#[derive(Debug, Default)]
struct Needed {
    lessons: Vec<Lesson>,
    /// The names of the notes that say the others.
    known: Vec<String>,
    needs: Vec<(String, bool, MemoryNeed)>,
    /// Those of `known` that the owner said are costly to forget.
    costly: Vec<String>,
}

impl Needed {
    fn of(
        lessons: Vec<Lesson>,
        used: &[String],
        memories: &Memories,
        start: &[SessionMemory],
    ) -> Self {
        let mut all = Self::default();
        let find = |name: &str| memories.notes.iter().find(|note| note.name == name);
        for lesson in lessons {
            // One that is about a wrong note is not known, whatever else it says.
            let known = lesson.known.as_deref().filter(|_| lesson.memory.is_none());
            let Some(note) = known.and_then(find) else {
                all.lessons.push(lesson);
                continue;
            };
            let started = observe::started(note, start);
            // One that was listed did not help, and no better place would have.
            if started.is_some_and(|started| !started.listed) {
                let missed = (note.name.clone(), note.everywhere, MemoryNeed::Missed);
                all.needs.push(missed);
            }
            if lesson.costly && !note.everywhere {
                all.costly.push(note.name.clone());
            }
            all.known.push(note.name.clone());
        }
        for note in used.iter().filter_map(|name| find(name)) {
            if observe::started(note, start).is_some() {
                let used = (note.name.clone(), note.everywhere, MemoryNeed::Used);
                all.needs.push(used);
            }
        }
        all
    }
}

/// Make the change that `outcome` stands for, or have it wait.
async fn edit(
    store: &dyn MemoryStore,
    session: &SessionId,
    outcome: &Outcome,
) -> Result<Did, MemoryProblem> {
    let edit = MemoryEdit::new(write::change(outcome), session.clone())
        .with_seen(outcome.seen.clone())
        .with_waits(outcome.why.clone());
    match store.edit(edit).await {
        Ok(MemoryMade::Made) => Ok(Did::Made),
        Ok(_) => Ok(Did::Waits),
        Err(MemoryProblem::NoRoomToWait) => Ok(Did::NoRoom),
        Err(problem) => Err(problem),
    }
}

fn why_not(problem: &MemoryProblem) -> &'static str {
    match problem {
        MemoryProblem::Declined => "you declined it before",
        MemoryProblem::Changed => "the memory changed meanwhile, or a change to it waits already",
        MemoryProblem::Owners => "it is about a memory that you wrote",
        MemoryProblem::Full => "there is no room for more memories",
        _ => "it cannot be a memory",
    }
}

/// One line for each reason in `dropped`.
fn counted(dropped: &[&'static str]) -> Vec<String> {
    let mut reasons: Vec<(&str, usize)> = Vec::new();
    for why in dropped {
        match reasons.iter_mut().find(|(reason, _)| reason == why) {
            Some((_, count)) => *count += 1,
            None => reasons.push((why, 1)),
        }
    }
    let said = reasons.into_iter().map(|(why, count)| match count {
        1 => format!("One more was found and dropped: {why}."),
        many => format!("{many} more were found and dropped: {why}."),
    });
    said.collect()
}

#[cfg(test)]
mod tests;
