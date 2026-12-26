//! The session, managers, and surface the commands are tested against.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures::StreamExt as _;
use servo_agent_sdk::{
    ChildSpec, CommandDoc, ConfigAdmin, ConfigApplied, CreateOpts, EndReason, Error, Event,
    EventPayload, EventStream, ForkOpts, FrontendServices, HistoryPage, Inspection, ListFilter,
    ModelInfo, ModelOffers, ModelPick, NoticeKind, OpenPage, Page, PageAct, PageAnswer,
    PageQuestion, PickItem, PluginAdmin, PriceTable, PromptAdornment, PromptReport, ProviderAdmin,
    ProviderSetUp, ReasoningInfo, ReloadReport, Result, ResumeOpts, ResumeTarget, SessionDriver,
    SessionHandle, SessionId, SessionOps, SessionRef, SessionSnapshot, SessionSurfaces, Sessions,
    SlashCommand, SlashCommandEntry, Spawned, StatusContribution, SwitchTo, Switched, TurnId,
    TurnOutcome, TurnReason, Warning,
};

/// The command `name` routes to, by its own name or by an alias.
pub(crate) fn named<'a>(
    commands: &'a [Arc<dyn SlashCommand>],
    name: &str,
) -> Option<&'a Arc<dyn SlashCommand>> {
    commands
        .iter()
        .find(|command| command.name() == name || command.aliases().contains(&name))
}

/// Run `/name args` on `surface`, which goes well or says what is wrong itself, and say
/// whether the command said that it did its work.
pub(crate) async fn does_its_work(
    name: &str,
    args: &str,
    surface: &Said,
    session: Arc<dyn SessionHandle>,
) -> bool {
    let commands = crate::builtins(PriceTable::default());
    let command = named(&commands, name).expect("a command");
    command
        .run(args, surface, session)
        .await
        .expect("none of these is an error");
    surface.heard_done()
}

/// A session that is either mid-turn forever or idle the moment it is asked,
/// and that records the model each switch asked for.
///
/// Busy is "`wait_idle` is pending", which is the question `running` asks and
/// the one a startup hook turn answers the same way: the turn has started as
/// far as the session is concerned, whether or not `turn.started` is logged.
#[derive(Debug)]
pub(crate) struct Fake {
    pub(crate) busy: bool,
    /// How many surfaces show it, when it does not end with the one it is in.
    pub(crate) surfaces: Option<usize>,
    pub(crate) current: Option<(String, String)>,
    pub(crate) refuse: bool,
    pub(crate) switches: Mutex<Vec<String>>,
    pub(crate) posture: Option<servo_agent_sdk::SandboxPosture>,
    pub(crate) reload_error: bool,
    pub(crate) reasoning: Mutex<ReasoningInfo>,
    pub(crate) refuse_reasoning: bool,
    pub(crate) efforts: Mutex<Vec<Option<String>>>,
    /// Whether a turn has finished, which is what a fork needs.
    pub(crate) finished: bool,
    /// The names the session was given.
    pub(crate) renames: Mutex<Vec<String>>,
    /// What the session says its system prompt is.
    pub(crate) prompt: Option<PromptReport>,
    /// What the session says it has committed.
    pub(crate) inspection: Option<Inspection>,
    /// The events the session has committed, when a test reads them.
    pub(crate) log: Vec<Event>,
    /// The models it offers.
    pub(crate) offers: Option<ModelOffers>,
}

impl Fake {
    pub(crate) fn ready() -> Arc<Self> {
        Arc::new(Self {
            busy: false,
            surfaces: None,
            current: None,
            refuse: false,
            switches: Mutex::new(Vec::new()),
            posture: None,
            reload_error: false,
            reasoning: Mutex::new(ReasoningInfo::default()),
            refuse_reasoning: false,
            efforts: Mutex::new(Vec::new()),
            finished: false,
            renames: Mutex::new(Vec::new()),
            prompt: None,
            inspection: None,
            log: Vec::new(),
            offers: None,
        })
    }

    /// An idle session that would ask a model and has sent no turn yet,
    /// which is what `/model` with nothing after it reports.
    pub(crate) fn showing(provider: &str, model: &str) -> Arc<Self> {
        Arc::new(Self {
            busy: false,
            surfaces: None,
            current: Some((provider.to_owned(), model.to_owned())),
            refuse: false,
            switches: Mutex::new(Vec::new()),
            posture: None,
            reload_error: false,
            reasoning: Mutex::new(ReasoningInfo::default()),
            refuse_reasoning: false,
            efforts: Mutex::new(Vec::new()),
            finished: false,
            renames: Mutex::new(Vec::new()),
            prompt: None,
            inspection: None,
            log: Vec::new(),
            offers: None,
        })
    }

    /// An idle session with a turn behind it, so there is something to fork.
    pub(crate) fn worked() -> Arc<Self> {
        Arc::new(Self {
            busy: false,
            surfaces: None,
            current: None,
            refuse: false,
            switches: Mutex::new(Vec::new()),
            posture: None,
            reload_error: false,
            reasoning: Mutex::new(ReasoningInfo::default()),
            refuse_reasoning: false,
            efforts: Mutex::new(Vec::new()),
            finished: true,
            renames: Mutex::new(Vec::new()),
            prompt: None,
            inspection: None,
            log: Vec::new(),
            offers: None,
        })
    }

    /// In the middle of a turn after one that finished, in a process of its own when
    /// `hosted`.
    pub(crate) fn in_a_later_turn(hosted: bool) -> Arc<Self> {
        let session = Arc::into_inner(Self::mid_turn()).expect("nobody else has it");
        Arc::new(Self {
            finished: true,
            surfaces: hosted.then_some(1),
            ..session
        })
    }

    pub(crate) fn mid_turn() -> Arc<Self> {
        Arc::new(Self {
            busy: true,
            surfaces: None,
            current: None,
            refuse: false,
            switches: Mutex::new(Vec::new()),
            posture: None,
            reload_error: false,
            reasoning: Mutex::new(ReasoningInfo::default()),
            refuse_reasoning: false,
            efforts: Mutex::new(Vec::new()),
            finished: false,
            renames: Mutex::new(Vec::new()),
            prompt: None,
            inspection: None,
            log: Vec::new(),
            offers: None,
        })
    }

    /// A session that will not take a model, for a reason that is nothing to
    /// do with the name it was given.
    pub(crate) fn refusing() -> Arc<Self> {
        Arc::new(Self {
            busy: false,
            surfaces: None,
            current: None,
            refuse: true,
            switches: Mutex::new(Vec::new()),
            posture: None,
            reload_error: false,
            reasoning: Mutex::new(ReasoningInfo::default()),
            refuse_reasoning: false,
            efforts: Mutex::new(Vec::new()),
            finished: false,
            renames: Mutex::new(Vec::new()),
            prompt: None,
            inspection: None,
            log: Vec::new(),
            offers: None,
        })
    }

    pub(crate) fn postured(posture: servo_agent_sdk::SandboxPosture) -> Arc<Self> {
        let mut session = Self::ready();
        Arc::get_mut(&mut session).expect("unique fake").posture = Some(posture);
        session
    }

    pub(crate) fn reload_failing() -> Arc<Self> {
        let session = Self::ready();
        let mut session = Arc::try_unwrap(session).expect("unique fake");
        session.reload_error = true;
        Arc::new(session)
    }

    /// An idle session whose model offers `supported` and asks for `effort`
    /// when one is given.
    pub(crate) fn effort(effort: Option<&str>, supported: &[&str]) -> Arc<Self> {
        Arc::new(Self {
            busy: false,
            surfaces: None,
            current: None,
            refuse: false,
            switches: Mutex::new(Vec::new()),
            posture: None,
            reasoning: Mutex::new(
                ReasoningInfo::default()
                    .with_effort(effort.map(str::to_owned))
                    .with_supported(supported.iter().map(|level| (*level).to_owned()).collect()),
            ),
            refuse_reasoning: false,
            efforts: Mutex::new(Vec::new()),
            finished: false,
            renames: Mutex::new(Vec::new()),
            prompt: None,
            inspection: None,
            log: Vec::new(),
            offers: None,
            reload_error: false,
        })
    }

    /// A session that says its system prompt is `report`.
    pub(crate) fn prompting(report: PromptReport) -> Arc<Self> {
        let mut fake = Self::ready();
        let this = Arc::get_mut(&mut fake).expect("the session is not shared yet");
        this.prompt = Some(report);
        fake
    }

    /// A session that says it has committed what `inspection` holds.
    pub(crate) fn inspecting(inspection: Inspection) -> Arc<Self> {
        let mut fake = Self::ready();
        let this = Arc::get_mut(&mut fake).expect("the session is not shared yet");
        this.inspection = Some(inspection);
        fake
    }

    /// A session whose log will not take `reasoning.changed`.
    pub(crate) fn refusing_effort(supported: &[&str]) -> Arc<Self> {
        let mut fake = Self::effort(None, supported);
        let this = Arc::get_mut(&mut fake).expect("the session is not shared yet");
        this.refuse_reasoning = true;
        fake
    }

    pub(crate) fn switches(&self) -> Vec<String> {
        self.switches
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    pub(crate) fn efforts(&self) -> Vec<Option<String>> {
        self.efforts
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    pub(crate) fn renames(&self) -> Vec<String> {
        self.renames
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }
}

#[async_trait]
impl SessionRef for Fake {
    fn id(&self) -> SessionId {
        SessionId::new("fake")
    }

    fn depth(&self) -> u8 {
        0
    }

    fn activity(&self) -> servo_agent_sdk::Activity {
        servo_agent_sdk::Activity::default()
            .with_busy(self.busy)
            .with_surfaces(self.surfaces)
    }

    fn sandbox(&self) -> Option<servo_agent_sdk::SandboxPosture> {
        self.posture.clone()
    }

    // A session that will not take a model is one whose log will not take a
    // record, so it refuses a name for the same reason.

    fn model(&self) -> String {
        self.current
            .as_ref()
            .map_or_else(String::new, |(provider, model)| {
                format!("{provider}/{model}")
            })
    }

    // A session that has been opened and has not sent a turn, which is the
    // state every surface opens in: it has committed no `session.created`
    // yet, so the log names no model. What it would ask is still a fact.

    fn reasoning(&self) -> ReasoningInfo {
        self.reasoning
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }
}

#[async_trait]
impl SessionOps for Fake {
    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(Error::Other("this session starts no children".into()))
    }

    async fn rename(&self, title: &str) -> Result<()> {
        if self.refuse {
            return Err(Error::Other("the session log could not be written".into()));
        }
        self.renames
            .lock()
            .expect("the record is not poisoned")
            .push(title.to_owned());
        Ok(())
    }
}

#[async_trait]
impl SessionDriver for Fake {
    async fn ask(&self, _task: &str) -> Result<String> {
        Err(Error::Other("this session takes no tasks".into()))
    }

    async fn send(&self, _input: servo_agent_sdk::Input) -> Result<TurnId> {
        Err(Error::Other("this session takes no input".into()))
    }

    async fn system_prompt(&self) -> Result<PromptReport> {
        self.prompt
            .clone()
            .ok_or_else(|| Error::Other("the session has not published its system prompt".into()))
    }

    async fn inspect(&self) -> Result<Inspection> {
        self.inspection
            .clone()
            .ok_or_else(|| Error::Other("this session cannot be inspected".into()))
    }

    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        Ok(futures::stream::empty().boxed())
    }
    async fn snapshot(&self) -> Result<SessionSnapshot> {
        let mut snapshot = SessionSnapshot::default();
        if self.finished {
            snapshot.turns.push(servo_agent_sdk::TurnRecord::new(
                TurnId::new("turn_1"),
                Some(TurnReason::Completed),
            ));
        }
        for event in &self.log {
            match &event.payload {
                EventPayload::TurnStarted { turn_id } => snapshot
                    .turns
                    .push(servo_agent_sdk::TurnRecord::new(turn_id.clone(), None)),
                EventPayload::TurnFinished { reason, .. } => {
                    let last = snapshot.turns.last_mut().expect("a turn that started");
                    last.reason = Some(*reason);
                }
                _ => {}
            }
        }
        Ok(snapshot)
    }

    /// Three events at most, so that every test reads more than one page.
    async fn history(&self, before: u64, _limit: usize) -> Result<HistoryPage> {
        let end = usize::try_from(before.saturating_sub(1))
            .unwrap_or(usize::MAX)
            .min(self.log.len());
        let start = end.saturating_sub(3);
        Ok(HistoryPage::new(self.log[start..end].to_vec(), start > 0))
    }

    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        if self.busy {
            return std::future::pending().await;
        }
        Ok(TurnOutcome::new(
            TurnId::new("turn"),
            TurnReason::Completed,
            "",
        ))
    }

    async fn set_reasoning(&self, effort: Option<&str>) -> Result<ReasoningInfo> {
        let mut info = self.reasoning.lock().expect("the record is not poisoned");
        self.efforts
            .lock()
            .expect("the record is not poisoned")
            .push(effort.map(str::to_owned));
        if self.refuse_reasoning {
            return Err(Error::Other("the log refused `reasoning.changed`".into()));
        }
        if let Some(level) = effort {
            if !info.supported.iter().any(|supported| supported == level) {
                return Err(Error::Invalid(format!(
                    "`{level}` is not a reasoning effort this model supports"
                )));
            }
            info.effort = Some(level.to_owned());
        } else {
            info.effort = None;
        }
        Ok(info.clone())
    }

    async fn set_model(&self, spec: &str) -> Result<ModelInfo> {
        self.switches
            .lock()
            .expect("the record is not poisoned")
            .push(spec.to_owned());
        if self.refuse {
            return Err(Error::Other("the log refused `model.changed`".into()));
        }
        Ok(ModelInfo::new("fake", spec.to_owned(), "fake"))
    }

    async fn models(&self, _refresh: bool) -> Result<ModelOffers> {
        self.offers
            .clone()
            .ok_or_else(|| Error::Other("this session offers no models".into()))
    }

    async fn apply_config(&self) -> Result<ConfigApplied> {
        if !self.busy {
            return self.reload().await.map(ConfigApplied::Now);
        }
        Ok(ConfigApplied::AfterTurn)
    }

    async fn reload(&self) -> Result<ReloadReport> {
        if self.reload_error {
            return Err(Error::Other("the config could not be read".into()));
        }
        let hash = "a".repeat(64);
        Ok(ReloadReport::new(
            servo_agent_sdk::Sha256Hex::new(hash.clone()),
            servo_agent_sdk::BlobRef::new(format!("sha256:{hash}")),
        )
        .with_plugins(vec![servo_agent_sdk::PluginRef::new(
            "core".into(),
            "1.0.0".into(),
        )])
        .with_slash_commands(vec!["reload".into()])
        .with_warnings(vec![
            confinement(),
            Warning::new("the system prompt changed", "nothing to do"),
        ])
        .with_attention(vec![confinement()]))
    }
}

/// The reload warning a person has to see.
fn confinement() -> Warning {
    Warning::new(
        "the sandbox executor changed from `macos` to `none`",
        "restart servo with the same executor policy, or keep the policy the running session has",
    )
}

/// A manager nothing here reaches: `/model` with a name asks the session.
pub(crate) struct NoManager;

#[async_trait]
impl Sessions for NoManager {
    async fn create(&self, _opts: CreateOpts) -> Result<servo_agent_sdk::Opened> {
        Err(Error::Other("this manager opens nothing".into()))
    }

    async fn resume(&self, _opts: ResumeOpts) -> Result<servo_agent_sdk::Opened> {
        Err(Error::Other("this manager resumes nothing".into()))
    }

    async fn list(&self, _filter: ListFilter) -> Result<servo_agent_sdk::Listing> {
        Ok(servo_agent_sdk::Listing::default())
    }

    fn models(&self) -> Vec<String> {
        Vec::new()
    }

    async fn close(&self, _session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
        Ok(())
    }
    async fn fork(&self, _opts: servo_agent_sdk::ForkOpts) -> Result<servo_agent_sdk::Forked> {
        Err(Error::Invalid("this manager cannot fork".to_owned()))
    }
}

impl SessionSurfaces for NoManager {}

/// A manager that hands back what a test told it to, and remembers what it
/// was asked for: which session was copied, and which one was asked to come back.
pub(crate) struct Manager {
    pub(crate) opened: Mutex<Option<Answer>>,
    pub(crate) resumed: Mutex<Vec<ResumeTarget>>,
    pub(crate) forked: Mutex<Vec<ForkOpts>>,
    /// What a fork answers with when it fails; `None` forks.
    pub(crate) fork_fails: Option<String>,
}

/// What a manager's next call hands back.
pub(crate) enum Answer {
    Opens(Arc<dyn SessionHandle>, Vec<Warning>),
    Fails(Error),
}

impl Manager {
    /// A manager that opens the session `Fake` stands for, saying `warnings`
    /// about it on the way.
    pub(crate) fn opening(warnings: &[&str]) -> Self {
        Self {
            opened: Mutex::new(Some(Answer::Opens(
                Fake::ready(),
                warnings
                    .iter()
                    .map(|said| Warning::new(*said, "resolve the reported condition and try again"))
                    .collect(),
            ))),
            ..Self::empty()
        }
    }

    /// A manager whose every call fails the same way.
    pub(crate) fn failing(error: Error) -> Self {
        Self {
            opened: Mutex::new(Some(Answer::Fails(error))),
            ..Self::empty()
        }
    }

    /// A manager with nothing stored, nothing to offer, and no session it
    /// will open.
    pub(crate) fn empty() -> Self {
        Self {
            opened: Mutex::new(Some(Answer::Fails(Error::Other(
                "this manager opens nothing".into(),
            )))),
            resumed: Mutex::new(Vec::new()),
            forked: Mutex::new(Vec::new()),
            fork_fails: None,
        }
    }

    pub(crate) fn forked(&self) -> Vec<ForkOpts> {
        self.forked
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    pub(crate) fn resumed(&self) -> Vec<ResumeTarget> {
        self.resumed
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    /// Take the answer this manager was built with, which is spent by the
    /// first call that asks for it.
    pub(crate) fn answer(&self) -> Result<servo_agent_sdk::Opened> {
        match self
            .opened
            .lock()
            .expect("the record is not poisoned")
            .take()
        {
            Some(Answer::Opens(session, warnings)) => {
                Ok(servo_agent_sdk::Opened::new(session).with_warnings(warnings))
            }
            Some(Answer::Fails(error)) => Err(error),
            None => Err(Error::Other("this manager was asked twice".into())),
        }
    }
}

#[async_trait]
impl Sessions for Manager {
    async fn create(&self, _opts: CreateOpts) -> Result<servo_agent_sdk::Opened> {
        self.answer()
    }

    async fn resume(&self, opts: ResumeOpts) -> Result<servo_agent_sdk::Opened> {
        self.resumed
            .lock()
            .expect("the record is not poisoned")
            .push(opts.target);
        self.answer()
    }

    async fn list(&self, _filter: ListFilter) -> Result<servo_agent_sdk::Listing> {
        Ok(servo_agent_sdk::Listing::default())
    }

    fn models(&self) -> Vec<String> {
        Vec::new()
    }

    async fn fork(&self, opts: ForkOpts) -> Result<servo_agent_sdk::Forked> {
        self.forked
            .lock()
            .expect("the record is not poisoned")
            .push(opts.clone());
        if let Some(error) = &self.fork_fails {
            return Err(Error::Other(error.clone()));
        }
        Ok(servo_agent_sdk::Forked::new(
            SessionId::new("forked"),
            servo_agent_sdk::ForkedFrom::new(
                SessionId::new(opts.source),
                opts.turn.unwrap_or(2),
                9,
            ),
            if opts.turn == Some(1) {
                TurnReason::Interrupted
            } else {
                TurnReason::Completed
            },
        ))
    }

    async fn close(&self, _session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
        Ok(())
    }
}

impl SessionSurfaces for Manager {}

/// A surface that only remembers what it was told.
pub(crate) struct Said {
    pub(crate) manager: Arc<dyn Sessions>,
    pub(crate) config: Option<Arc<dyn ConfigAdmin>>,
    pub(crate) plugins: Option<Arc<dyn PluginAdmin>>,
    pub(crate) said: Mutex<Vec<String>>,
    /// Which of what was said was a notice rather than printed.
    pub(crate) noted: Mutex<Vec<String>>,
    pub(crate) warnings: Mutex<Vec<Warning>>,
    pub(crate) switched: Mutex<Vec<String>>,
    pub(crate) replaced: Mutex<Option<Vec<Arc<SlashCommandEntry>>>>,
    pub(crate) replaced_statuses: Mutex<Option<Vec<Arc<dyn StatusContribution>>>>,
    pub(crate) replaced_adornments: Mutex<Option<Vec<Arc<dyn PromptAdornment>>>>,
    /// What the host says an open session loaded, when the surface has one.
    pub(crate) surfaces: Option<Arc<dyn SessionSurfaces>>,
    /// What the commands asked to be shown as a page.
    pub(crate) pages: Mutex<Vec<Page>>,
    /// Whether the surface can show a page.
    pub(crate) paging: bool,
    /// What the person does on the pages that stay up, and closes each at the end of.
    up: Arc<Up>,
    /// What the person chooses from a list of models, on a surface that has one.
    pub(crate) picks: Option<Option<ModelPick>>,
    /// What sets providers up, on a surface that can.
    pub(crate) providers: Option<Arc<dyn ProviderAdmin>>,
    /// What the person sets up, when they are led through it.
    pub(crate) set_up: Option<ProviderSetUp>,
    /// The row the person takes of a list, and what the lists were called.
    pub(crate) takes: Option<usize>,
    pub(crate) offered: Mutex<Vec<String>>,
    /// How often a command said that it did its work.
    done: AtomicUsize,
}

/// What happens on the pages a command keeps up.
#[derive(Default)]
struct Up {
    /// What the person does, a `None` closing the page. They close it once this is empty.
    acts: Mutex<VecDeque<Option<PageAct>>>,
    answers: Mutex<VecDeque<Option<PageAnswer>>>,
    asked: Mutex<Vec<PageQuestion>>,
    shown: Mutex<Vec<Page>>,
    said: Mutex<Vec<String>>,
}

struct UpPage(Arc<Up>);

#[async_trait]
impl OpenPage for UpPage {
    async fn next(&self) -> Option<PageAct> {
        self.0.acts.lock().unwrap().pop_front().flatten()
    }

    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer> {
        self.0.asked.lock().unwrap().push(question);
        self.0.answers.lock().unwrap().pop_front().flatten()
    }

    fn show(&self, page: Page) {
        self.0.shown.lock().unwrap().push(page);
    }

    fn say(&self, text: &str) {
        self.0.said.lock().unwrap().push(text.to_owned());
    }
}

impl Said {
    pub(crate) fn new() -> Self {
        Self::over(Arc::new(NoManager))
    }

    pub(crate) fn over(manager: Arc<dyn Sessions>) -> Self {
        Self {
            manager,
            config: None,
            plugins: None,
            said: Mutex::new(Vec::new()),
            noted: Mutex::new(Vec::new()),
            warnings: Mutex::new(Vec::new()),
            switched: Mutex::new(Vec::new()),
            replaced: Mutex::new(None),
            replaced_statuses: Mutex::new(None),
            replaced_adornments: Mutex::new(None),
            surfaces: None,
            pages: Mutex::new(Vec::new()),
            paging: true,
            up: Arc::default(),
            picks: None,
            providers: None,
            set_up: None,
            takes: None,
            offered: Mutex::new(Vec::new()),
            done: AtomicUsize::new(0),
        }
    }

    /// The same surface, where the person does each action on the row it names, and
    /// closes the page where there is a `None`.
    pub(crate) fn acting(self, acts: &[Option<(&str, &str)>]) -> Self {
        let acts = acts
            .iter()
            .map(|act| act.map(|(action, row)| PageAct::new(action, vec![row.to_owned()])));
        self.up.acts.lock().unwrap().extend(acts);
        self
    }

    /// The same surface, where what is asked on a page is answered with these in turn, and
    /// the person goes back from anything after them.
    pub(crate) fn answering(self, answers: Vec<PageAnswer>) -> Self {
        let answers = answers.into_iter().map(Some);
        self.up.answers.lock().unwrap().extend(answers);
        self
    }

    pub(crate) fn asked(&self) -> Vec<PageQuestion> {
        self.up.asked.lock().unwrap().clone()
    }

    /// Every page that was opened or shown in place of one, in order.
    pub(crate) fn shown(&self) -> Vec<Page> {
        self.up.shown.lock().unwrap().clone()
    }

    /// What was said on the pages.
    pub(crate) fn told(&self) -> Vec<String> {
        self.up.said.lock().unwrap().clone()
    }

    pub(crate) fn config<M: Sessions + ConfigAdmin + 'static>(manager: Arc<M>) -> Self {
        let mut said = Self::over(manager.clone());
        said.config = Some(manager);
        said
    }

    pub(crate) fn plugins<M: Sessions + PluginAdmin + 'static>(manager: Arc<M>) -> Self {
        let mut said = Self::over(manager.clone());
        said.plugins = Some(manager);
        said
    }

    /// The same surface, on a host that says what a session loaded.
    pub(crate) fn with_surfaces(mut self, surfaces: Arc<dyn SessionSurfaces>) -> Self {
        self.surfaces = Some(surfaces);
        self
    }

    pub(crate) fn replaced_adornments(&self) -> Option<Vec<Arc<dyn PromptAdornment>>> {
        self.replaced_adornments
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    /// The same surface, with nowhere to show a page.
    pub(crate) fn without_pages(mut self) -> Self {
        self.paging = false;
        self
    }

    pub(crate) fn pages(&self) -> Vec<Page> {
        self.pages
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    pub(crate) fn said(&self) -> Vec<String> {
        self.said
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    pub(crate) fn noted(&self) -> Vec<String> {
        self.noted
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    pub(crate) fn warnings(&self) -> Vec<Warning> {
        self.warnings
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    pub(crate) fn warned(&self) -> Vec<String> {
        self.warnings()
            .into_iter()
            .map(|warning| warning.message)
            .collect()
    }

    /// Whether a command said that it did its work, which is what a surface that holds
    /// the lines sent behind one goes on when all it had to say is a notice.
    pub(crate) fn heard_done(&self) -> bool {
        self.done.load(Ordering::SeqCst) > 0
    }

    pub(crate) fn switched(&self) -> Vec<String> {
        self.switched
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    pub(crate) fn replaced(&self) -> Option<Vec<Arc<SlashCommandEntry>>> {
        self.replaced
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    pub(crate) fn replaced_statuses(&self) -> Option<Vec<Arc<dyn StatusContribution>>> {
        self.replaced_statuses
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }
}

#[async_trait]
impl FrontendServices for Said {
    fn print(&self, markdown: &str) {
        self.said
            .lock()
            .expect("the record is not poisoned")
            .push(markdown.to_owned());
    }

    fn notice(&self, _kind: NoticeKind, message: &str) {
        self.noted
            .lock()
            .expect("the record is not poisoned")
            .push(message.to_owned());
        self.print(message);
    }

    fn warn(&self, warning: &Warning) {
        self.warnings
            .lock()
            .expect("the record is not poisoned")
            .push(warning.clone());
    }

    fn done(&self) {
        self.done.fetch_add(1, Ordering::SeqCst);
    }

    async fn ask(&self, _question: &str) -> Result<String> {
        Ok(String::new())
    }

    async fn pick(&self, title: &str, _items: Vec<PickItem>) -> Result<Option<usize>> {
        self.offered
            .lock()
            .expect("the record is not poisoned")
            .push(title.to_owned());
        Ok(self.takes)
    }

    fn providers(&self) -> Option<Arc<dyn ProviderAdmin>> {
        self.providers.clone()
    }

    async fn set_up_provider(&self) -> Result<Option<ProviderSetUp>> {
        Ok(self.set_up.clone())
    }

    async fn pick_model(&self, _offers: ModelOffers) -> Result<Option<ModelPick>> {
        self.picks
            .clone()
            .ok_or_else(|| Error::Invalid("this surface cannot show a list of models".into()))
    }

    async fn page(&self, page: Page) -> Result<()> {
        if !self.paging {
            return Err(Error::Invalid("this surface cannot show a page".into()));
        }
        self.pages
            .lock()
            .expect("the record is not poisoned")
            .push(page);
        Ok(())
    }

    async fn open_page(&self, page: Page) -> Result<Box<dyn OpenPage>> {
        self.up.shown.lock().unwrap().push(page);
        Ok(Box::new(UpPage(Arc::clone(&self.up))))
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        self.manager.clone()
    }

    fn config(&self) -> Option<Arc<dyn ConfigAdmin>> {
        self.config.clone()
    }

    fn plugins(&self) -> Option<Arc<dyn PluginAdmin>> {
        self.plugins.clone()
    }

    async fn switch_to(&self, to: SwitchTo) -> Result<Switched> {
        let opened = match to {
            SwitchTo::Stored(stored) => {
                let here = std::env::current_dir().expect("the tests run in a directory");
                let opts = ResumeOpts::new(ResumeTarget::Id(stored.id), here);
                self.manager.resume(opts).await?
            }
            _ => return Err(Error::Invalid("not a session to open".to_owned())),
        };
        for warning in &opened.warnings {
            self.warn(warning);
        }
        self.switched
            .lock()
            .expect("the record is not poisoned")
            .push(opened.session.id().to_string());
        Ok(Switched::new(opened.session.id()).with_cwd(opened.session.cwd()))
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn replace_slash_commands(&self, commands: Vec<Arc<SlashCommandEntry>>) {
        *self.replaced.lock().expect("the record is not poisoned") = Some(commands);
    }

    fn replace_statuses(&self, statuses: Vec<Arc<dyn StatusContribution>>) {
        *self
            .replaced_statuses
            .lock()
            .expect("the record is not poisoned") = Some(statuses);
    }

    fn replace_prompt_adornments(&self, adornments: Vec<Arc<dyn PromptAdornment>>) {
        *self
            .replaced_adornments
            .lock()
            .expect("the record is not poisoned") = Some(adornments);
    }

    fn surfaces(&self) -> Option<Arc<dyn SessionSurfaces>> {
        self.surfaces.clone()
    }

    fn quit(&self) {}
}
