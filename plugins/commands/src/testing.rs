//! The session, managers, and surface the commands are tested against.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures::StreamExt as _;
use servo_agent_plugin_sdk::{
    ApprovalRecord, ApprovalReport, ChildSpec, CommandDoc, ConfigAdmin, ConfigApplied, CreateOpts,
    EndReason, Error, Event, EventPayload, EventStream, FileDiff, ForkChanges, ForkOpts,
    FrontendServices, HistoryPage, ImportReport, Inspection, ListFilter, ModelInfo, ModelOffers,
    ModelPick, NoticeKind, OpenPage, Page, PageAct, PageAnswer, PageContent, PagePart,
    PageQuestion, PermissionCheck, PermissionMode, PermissionReport, PickItem, PluginAdmin,
    PriceTable, PromptAdornment, PromptReport, ProviderAdmin, ProviderSetUp, ReasoningInfo,
    ReloadReport, Result, ResumeOpts, ResumeTarget, SessionDriver, SessionHandle, SessionId,
    SessionMeta, SessionOps, SessionRef, SessionSnapshot, SessionSurfaces, Sessions, Sheet,
    SlashCommand, SlashCommandEntry, Spawned, StatusContribution, SwitchTo, Switched, Taken,
    TurnId, TurnOutcome, TurnReason, Warning,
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
#[derive(Debug, Default)]
pub(crate) struct Fake {
    pub(crate) busy: bool,
    /// How many surfaces show it, when it does not end with the one it is in.
    pub(crate) surfaces: Option<usize>,
    pub(crate) current: Option<(String, String)>,
    pub(crate) refuse: bool,
    pub(crate) switches: Mutex<Vec<String>>,
    pub(crate) posture: Option<servo_agent_plugin_sdk::SandboxPosture>,
    pub(crate) reload_error: bool,
    pub(crate) reasoning: Mutex<ReasoningInfo>,
    pub(crate) refuse_reasoning: bool,
    pub(crate) efforts: Mutex<Vec<Option<String>>>,
    /// Whether a turn has finished, which is what a fork needs.
    pub(crate) finished: bool,
    /// What the session is called.
    pub(crate) title: Mutex<Option<String>>,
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
    /// What decides its commands, which can be changed.
    pub(crate) deciding: Option<servo_agent_plugin_sdk::testing::FakeSession>,
    /// What it says would become of any command.
    pub(crate) check: Option<PermissionCheck>,
    pub(crate) approvals: Vec<ApprovalRecord>,
    pub(crate) reruns: Option<ApprovalReport>,
    /// How often it was told to go by the config again, and whether it refuses to.
    pub(crate) applied: AtomicUsize,
    pub(crate) refuse_config: bool,
}

impl Fake {
    pub(crate) fn ready() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// An idle session that would ask a model and has sent no turn yet,
    /// which is what `/model` with nothing after it reports.
    pub(crate) fn showing(provider: &str, model: &str) -> Arc<Self> {
        Arc::new(Self {
            current: Some((provider.to_owned(), model.to_owned())),
            ..Self::default()
        })
    }

    /// An idle session with a turn behind it, so there is something to fork.
    pub(crate) fn worked() -> Arc<Self> {
        Arc::new(Self {
            finished: true,
            ..Self::default()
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
            ..Self::default()
        })
    }

    /// A session that will not take a model, for a reason that is nothing to
    /// do with the name it was given.
    pub(crate) fn refusing() -> Arc<Self> {
        Arc::new(Self {
            refuse: true,
            ..Self::default()
        })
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
            reasoning: Mutex::new(
                ReasoningInfo::default()
                    .with_effort(effort.map(str::to_owned))
                    .with_supported(supported.iter().map(|level| (*level).to_owned()).collect()),
            ),
            ..Self::default()
        })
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
    fn title(&self) -> Option<String> {
        self.title.lock().expect("held").clone()
    }

    fn id(&self) -> SessionId {
        SessionId::new("fake")
    }

    fn depth(&self) -> u8 {
        0
    }

    fn activity(&self) -> servo_agent_plugin_sdk::Activity {
        servo_agent_plugin_sdk::Activity::default()
            .with_busy(self.busy)
            .with_surfaces(self.surfaces)
    }

    fn sandbox(&self) -> Option<servo_agent_plugin_sdk::SandboxPosture> {
        self.posture.clone()
    }

    fn approval_report(&self) -> Option<ApprovalReport> {
        self.reruns.clone()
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
    async fn models(&self, _refresh: bool) -> Result<ModelOffers> {
        self.offers
            .clone()
            .ok_or_else(|| Error::Other("this session offers no models".into()))
    }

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

    async fn send(&self, _input: servo_agent_plugin_sdk::Input) -> Result<TurnId> {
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
        snapshot.approvals.clone_from(&self.approvals);
        if self.finished {
            snapshot.turns.push(servo_agent_plugin_sdk::TurnRecord::new(
                TurnId::new("turn_1"),
                Some(TurnReason::Completed),
            ));
        }
        for event in &self.log {
            match &event.payload {
                EventPayload::TurnStarted { turn_id } => snapshot.turns.push(
                    servo_agent_plugin_sdk::TurnRecord::new(turn_id.clone(), None),
                ),
                EventPayload::TurnFinished { reason, .. } => {
                    let last = snapshot.turns.last_mut().expect("a turn that started");
                    last.reason = Some(*reason);
                }
                _ => {}
            }
        }
        Ok(snapshot)
    }

    async fn permissions(&self) -> Result<PermissionReport> {
        match &self.deciding {
            Some(session) => session.permissions().await,
            None => Err(Error::Other("this session has no permissions".into())),
        }
    }

    async fn set_permission_mode(&self, mode: PermissionMode) -> Result<()> {
        match &self.deciding {
            Some(session) => session.set_permission_mode(mode).await,
            None => Err(Error::Other("this session has no permissions".into())),
        }
    }

    async fn forget_permission(&self, pattern: Option<&str>) -> Result<usize> {
        match &self.deciding {
            Some(session) => session.forget_permission(pattern).await,
            None => Ok(0),
        }
    }

    async fn check_permissions(&self, _line: &str) -> Result<PermissionCheck> {
        self.check
            .clone()
            .ok_or_else(|| Error::Invalid("this session checks nothing".into()))
    }

    async fn apply_config(&self) -> Result<ConfigApplied> {
        if self.refuse_config {
            return Err(Error::Invalid("model.default is not set".into()));
        }
        self.applied.fetch_add(1, Ordering::SeqCst);
        if self.busy {
            return Ok(ConfigApplied::AfterTurn);
        }
        self.reload().await.map(ConfigApplied::Now)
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
        let (provider, model) = spec.split_once('/').unwrap_or(("fake", spec));
        Ok(ModelInfo::new(provider, model, "fake"))
    }

    async fn reload(&self) -> Result<ReloadReport> {
        if self.reload_error {
            return Err(Error::Other("the config could not be read".into()));
        }
        let hash = "a".repeat(64);
        Ok(ReloadReport::new(
            servo_agent_plugin_sdk::Sha256Hex::new(hash.clone()),
            servo_agent_plugin_sdk::BlobRef::new(format!("sha256:{hash}")),
        )
        .with_plugins(vec![servo_agent_plugin_sdk::PluginRef::new(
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
    async fn create(&self, _opts: CreateOpts) -> Result<servo_agent_plugin_sdk::Opened> {
        Err(Error::Other("this manager opens nothing".into()))
    }

    async fn resume(&self, _opts: ResumeOpts) -> Result<servo_agent_plugin_sdk::Opened> {
        Err(Error::Other("this manager resumes nothing".into()))
    }

    async fn list(&self, _filter: ListFilter) -> Result<servo_agent_plugin_sdk::Listing> {
        Ok(servo_agent_plugin_sdk::Listing::default())
    }

    async fn close(&self, _session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
        Ok(())
    }
    async fn fork(
        &self,
        _opts: servo_agent_plugin_sdk::ForkOpts,
    ) -> Result<servo_agent_plugin_sdk::Forked> {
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
    /// Where a fork says it works, and what else it says.
    pub(crate) fork_place: Option<(servo_agent_plugin_sdk::protocol::ForkWorkspace, Vec<String>)>,
    /// What there is to choose before a fork that names no files.
    pub(crate) fork_start: servo_agent_plugin_sdk::ForkStart,
    /// The sessions it lists.
    pub(crate) stored: Vec<SessionMeta>,
    /// What it says is new in a fork, the next answer first; the last one stays.
    pub(crate) changes: Mutex<Vec<ForkChanges>>,
    /// Why a take fails, one refusal each.
    pub(crate) refusals: Mutex<Vec<String>>,
    /// What was taken, as the fork and what was seen of it, and what was put back.
    pub(crate) taken: Mutex<Vec<(SessionId, String)>>,
    pub(crate) untaken: Mutex<Vec<SessionId>>,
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
            fork_place: None,
            fork_start: servo_agent_plugin_sdk::ForkStart::default(),
            stored: Vec::new(),
            changes: Mutex::default(),
            refusals: Mutex::default(),
            taken: Mutex::default(),
            untaken: Mutex::default(),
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
    pub(crate) fn answer(&self) -> Result<servo_agent_plugin_sdk::Opened> {
        match self
            .opened
            .lock()
            .expect("the record is not poisoned")
            .take()
        {
            Some(Answer::Opens(session, warnings)) => {
                Ok(servo_agent_plugin_sdk::Opened::new(session).with_warnings(warnings))
            }
            Some(Answer::Fails(error)) => Err(error),
            None => Err(Error::Other("this manager was asked twice".into())),
        }
    }
}

#[async_trait]
impl Sessions for Manager {
    async fn create(&self, _opts: CreateOpts) -> Result<servo_agent_plugin_sdk::Opened> {
        self.answer()
    }

    async fn resume(&self, opts: ResumeOpts) -> Result<servo_agent_plugin_sdk::Opened> {
        self.resumed
            .lock()
            .expect("the record is not poisoned")
            .push(opts.target);
        self.answer()
    }

    async fn list(&self, _filter: ListFilter) -> Result<servo_agent_plugin_sdk::Listing> {
        Ok(servo_agent_plugin_sdk::Listing::default().with_entries(self.stored.clone()))
    }

    async fn fork_changes(&self, session: &SessionId) -> Result<ForkChanges> {
        let mut changes = self.changes.lock().expect("the record is not poisoned");
        let place = changes.iter().position(|new| new.session == *session);
        let place = place.ok_or_else(|| Error::Other("the folder is gone".into()))?;
        let more = changes.iter().skip(place + 1);
        Ok(match more.into_iter().any(|new| new.session == *session) {
            true => changes.remove(place),
            false => changes[place].clone(),
        })
    }

    async fn fork_file(&self, changes: &ForkChanges, file: usize) -> Result<FileDiff> {
        match changes.files[file].status {
            servo_agent_plugin_sdk::ChangeStatus::Deleted => Err(Error::Other("no lines".into())),
            _ => Ok(FileDiff::Binary),
        }
    }

    async fn fork_take(&self, session: &SessionId, seen: &str) -> Result<Taken> {
        let refusal = self.refusals.lock().expect("not poisoned").pop();
        if let Some(why) = refusal {
            return Err(Error::Other(why));
        }
        let taken = (session.clone(), seen.to_owned());
        self.taken.lock().expect("not poisoned").push(taken);
        let new = self.fork_changes(session).await?;
        let files = new.files.into_iter().map(|file| file.path).collect();
        Ok(Taken::new(new.branch, new.to, files))
    }

    async fn fork_untake(&self, session: &SessionId) -> Result<Taken> {
        let mut untaken = self.untaken.lock().expect("not poisoned");
        untaken.push(session.clone());
        Ok(Taken::new("otter", "/work", vec!["a.rs".to_owned()]))
    }

    async fn fork_start(&self, opts: &ForkOpts) -> Result<servo_agent_plugin_sdk::ForkStart> {
        Ok(match opts.files.is_some() || opts.here {
            true => servo_agent_plugin_sdk::ForkStart::default(),
            false => self.fork_start.clone(),
        })
    }

    async fn fork(&self, opts: ForkOpts) -> Result<servo_agent_plugin_sdk::Forked> {
        self.forked
            .lock()
            .expect("the record is not poisoned")
            .push(opts.clone());
        if let Some(error) = &self.fork_fails {
            return Err(Error::Other(error.clone()));
        }
        let (place, notes) = self.fork_place.clone().unzip();
        Ok(servo_agent_plugin_sdk::Forked::new(
            SessionId::new("forked"),
            servo_agent_plugin_sdk::ForkedFrom::new(
                SessionId::new(opts.source),
                opts.turn.unwrap_or(2),
                9,
            )
            .with_workspace(place),
            if opts.turn == Some(1) {
                TurnReason::Interrupted
            } else {
                TurnReason::Completed
            },
        )
        .with_notes(notes.unwrap_or_default()))
    }

    async fn close(&self, _session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
        Ok(())
    }
}

impl SessionSurfaces for Manager {}

/// What the person does on a page that is kept open.
#[derive(Clone, Debug)]
pub(crate) enum Does {
    Act(PageAct),
    /// An answer to what it asks, or none by going back.
    Answer(Option<PageAnswer>),
}

/// What a page that is kept open did.
#[derive(Clone, Debug)]
pub(crate) enum Seen {
    Page(Box<Page>),
    Asked(Box<PageQuestion>),
    Said(String),
}

/// A page on which the person does what the test says and then closes it.
struct Opened {
    does: Arc<Mutex<VecDeque<Does>>>,
    acts: Arc<Mutex<VecDeque<Option<PageAct>>>>,
    answers: Arc<Mutex<VecDeque<Option<PageAnswer>>>>,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Opened {
    fn saw(&self, what: Seen) {
        let mut seen = self.seen.lock().expect("the record is not poisoned");
        seen.push(what);
    }

    fn does(&self) -> Option<Does> {
        let mut does = self.does.lock().expect("the script is not poisoned");
        does.pop_front()
    }
}

#[async_trait]
impl OpenPage for Opened {
    async fn next(&self) -> Option<PageAct> {
        // Whatever the command does beside the page is done before the person moves.
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        match self.does() {
            Some(Does::Act(act)) => Some(act),
            Some(Does::Answer(answer)) => panic!("nothing was asked for {answer:?}"),
            None => self.acts.lock().unwrap().pop_front().flatten(),
        }
    }

    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer> {
        self.saw(Seen::Asked(Box::new(question.clone())));
        match self.does() {
            Some(Does::Answer(answer)) => answer,
            Some(Does::Act(act)) => panic!("{question:?} was still asked at {act:?}"),
            None => self.answers.lock().unwrap().pop_front().flatten(),
        }
    }

    fn show(&self, page: Page) {
        self.saw(Seen::Page(Box::new(page)));
    }

    fn say(&self, text: &str) {
        self.saw(Seen::Said(text.to_owned()));
    }
}

/// What a page that takes actions shows: its title, each row with its cells, and what there
/// is to read of the row, one line a part.
pub(crate) fn shown(page: &Page) -> (String, Vec<String>, Vec<Vec<String>>) {
    let PageContent::Browser { browser, sheets } = &page.content else {
        panic!("not a list: {}", page.title);
    };
    let rows = browser.rows.iter().map(|row| {
        let cells = row.cells.iter().map(|cell| cell.text.as_str());
        let said: Vec<&str> = [row.mark.text.as_str(), &row.text]
            .into_iter()
            .chain(cells)
            .filter(|said| !said.is_empty())
            .collect();
        said.join(" | ")
    });
    // A page is read on a thread that can wait.
    let read = std::thread::scope(|threads| {
        let reading = threads.spawn(|| {
            let read = (0..browser.rows.len()).map(|row| {
                let parts = sheets.read(row, Sheet::Details).into_iter();
                parts.map(|part| line(&part)).collect()
            });
            read.collect()
        });
        reading.join().expect("the page is read")
    });
    (page.title.clone(), rows.collect(), read)
}

/// `part` as a line of text.
pub(crate) fn line(part: &PagePart) -> String {
    match part {
        PagePart::Text { text, .. }
        | PagePart::Note { text }
        | PagePart::KeyHint { text }
        | PagePart::Command { text }
        | PagePart::Heading { text, .. } => text.clone(),
        PagePart::Field { name, value, .. } => format!("{name}: {value}"),
        PagePart::Diff { path, .. } => format!("The lines of {path}"),
        PagePart::File { path, note, .. } => format!("{note}: {path}"),
        part => format!("{part:?}"),
    }
}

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
    /// What was put in the prompt, on a surface that has one.
    pub(crate) filled: Option<Mutex<Vec<String>>>,
    pub(crate) replaced: Mutex<Option<Vec<Arc<SlashCommandEntry>>>>,
    pub(crate) replaced_statuses: Mutex<Option<Vec<Arc<dyn StatusContribution>>>>,
    pub(crate) replaced_adornments: Mutex<Option<Vec<Arc<dyn PromptAdornment>>>>,
    /// What the host says an open session loaded, when the surface has one.
    pub(crate) surfaces: Option<Arc<dyn SessionSurfaces>>,
    /// What the commands asked to be shown as a page.
    pub(crate) pages: Mutex<Vec<Page>>,
    /// Whether the surface can show a page.
    pub(crate) paging: bool,
    /// What the person chooses from a list of models, on a surface that has one.
    pub(crate) picks: Option<Option<ModelPick>>,
    /// What sets providers up, on a surface that can.
    pub(crate) providers: Option<Arc<dyn ProviderAdmin>>,
    /// What the person sets up, when they are led through it.
    pub(crate) set_up: Option<ProviderSetUp>,
    /// What the person brings from other tools, on a surface that can.
    pub(crate) imported: Option<Option<ImportReport>>,
    imports: Mutex<Vec<String>>,
    /// The row the person takes of a list, and what the lists were called.
    pub(crate) takes: Option<usize>,
    pub(crate) offered: Mutex<Vec<String>>,
    /// The rows of those, each its label and its second line.
    pub(crate) rows: Mutex<Vec<(String, Option<String>)>>,
    /// What the person does on a page that is kept open, in order.
    pub(crate) does: Arc<Mutex<VecDeque<Does>>>,
    /// What they do after that, a `None` closing the page, and what they answer meanwhile.
    acts: Arc<Mutex<VecDeque<Option<PageAct>>>>,
    answers: Arc<Mutex<VecDeque<Option<PageAnswer>>>>,
    /// What such a page showed, asked, and said.
    pub(crate) seen: Arc<Mutex<Vec<Seen>>>,
    /// How often a command said that it did its work.
    done: AtomicUsize,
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
            filled: None,
            replaced: Mutex::new(None),
            replaced_statuses: Mutex::new(None),
            replaced_adornments: Mutex::new(None),
            surfaces: None,
            pages: Mutex::new(Vec::new()),
            paging: true,
            picks: None,
            providers: None,
            set_up: None,
            imported: None,
            imports: Mutex::default(),
            takes: None,
            offered: Mutex::new(Vec::new()),
            rows: Mutex::default(),
            does: Arc::default(),
            acts: Arc::default(),
            answers: Arc::default(),
            seen: Arc::default(),
            done: AtomicUsize::new(0),
        }
    }

    /// The same surface, where the person does each action on the row it names, and
    /// closes the page where there is a `None`.
    pub(crate) fn acting(self, acts: &[Option<(&str, &str)>]) -> Self {
        let acts = acts
            .iter()
            .map(|act| act.map(|(action, row)| PageAct::new(action, vec![row.to_owned()])));
        self.acts.lock().unwrap().extend(acts);
        self
    }

    /// The same surface, where what is asked on a page is answered with these in turn, and
    /// the person goes back from anything after them.
    pub(crate) fn answering(self, answers: Vec<PageAnswer>) -> Self {
        let answers = answers.into_iter().map(Some);
        self.answers.lock().unwrap().extend(answers);
        self
    }

    pub(crate) fn asked(&self) -> Vec<PageQuestion> {
        let seen = self.seen.lock().expect("the record is not poisoned");
        let picked = seen.iter().filter_map(|seen| match seen {
            Seen::Asked(it) => Some((**it).clone()),
            _ => None,
        });
        picked.collect()
    }

    /// Every page that was opened or shown in place of one, in order.
    pub(crate) fn shown(&self) -> Vec<Page> {
        let seen = self.seen.lock().expect("the record is not poisoned");
        let picked = seen.iter().filter_map(|seen| match seen {
            Seen::Page(it) => Some((**it).clone()),
            _ => None,
        });
        picked.collect()
    }

    /// What was said on the pages.
    pub(crate) fn told(&self) -> Vec<String> {
        let seen = self.seen.lock().expect("the record is not poisoned");
        let picked = seen.iter().filter_map(|seen| match seen {
            Seen::Said(it) => Some(it.clone()),
            _ => None,
        });
        picked.collect()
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

    /// Which tools were asked for, one by one.
    pub(crate) fn imports(&self) -> Vec<String> {
        self.imports.lock().expect("not poisoned").clone()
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
    fn fill_prompt(&self, text: &str) -> Result<()> {
        let Some(filled) = &self.filled else {
            return Err(Error::Invalid("there is no prompt to fill".to_owned()));
        };
        filled
            .lock()
            .expect("the record is not poisoned")
            .push(text.to_owned());
        Ok(())
    }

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

    async fn pick(&self, title: &str, items: Vec<PickItem>) -> Result<Option<usize>> {
        let rows = items.into_iter().map(|item| (item.label, item.detail));
        self.rows
            .lock()
            .expect("the record is not poisoned")
            .extend(rows);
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

    async fn import_setup(&self, only: Option<&str>) -> Result<Option<ImportReport>> {
        let only = only.unwrap_or("all").to_owned();
        self.imports.lock().expect("not poisoned").push(only);
        self.imported
            .clone()
            .ok_or_else(|| Error::Invalid("this surface brings nothing".to_owned()))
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
        self.page(page.clone()).await?;
        let up = Opened {
            does: Arc::clone(&self.does),
            acts: Arc::clone(&self.acts),
            answers: Arc::clone(&self.answers),
            seen: Arc::clone(&self.seen),
        };
        up.saw(Seen::Page(Box::new(page)));
        Ok(Box::new(up))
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
