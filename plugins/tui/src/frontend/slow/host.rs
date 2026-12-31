//! A host whose every call can be kept waiting.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use futures::future::BoxFuture;
use servo_agent_sdk::palette::Theme;
use servo_agent_sdk::protocol::connection::{HandoffDraft, HandoffTo};
use servo_agent_sdk::{
    Activity, AgentInfo, AgentLoad, ApprovalDecision, ApprovalId, BackgroundProcesses,
    BackgroundStatus, BackgroundUnverified, BackgroundWake, BackgroundWakeListener, CallId,
    ChildHandle, ChildSpec, CommittedPayload, Completion, Completions, ConfigAdmin, ConfigApply,
    ConfigChange, ConfigEntry, CreateOpts, Deleted, Deletion, Delivery, EndReason, Error, Event,
    EventStream, ExportRequest, ForkOpts, Forked, GrantDecision, GrantId, HistoryPage, Input,
    ListFilter, Listing, ModelInfo, Opened, PermissionAnswer, PermissionId, PermissionMode,
    PermissionPattern, PermissionReport, Placed, Presentation, Preview, QuestionId, QuestionReply,
    QueueId, Reconnected, Result, ResumeOpts, Row, RowEntry, RowTemplate, RunningSession,
    RunningState, SearchStream, SessionControl, SessionDriver, SessionHandle, SessionId,
    SessionLibrary, SessionOps, SessionQuery, SessionRef, SessionSnapshot, SessionSurfaces,
    Sessions, ShownWidget, SlashCommandEntry, Spawned, Standing, StatusContribution, StoredList,
    ThemeAdmin, ThemeList, TurnId, TurnOutcome, TurnReason, UsageQuery, UsageStream, WatchFrom,
    Watched, WidgetAnswer,
};
use tokio::sync::watch;

use crate::agents::fake::FakeTree;

/// What a session writes for whoever goes on with its work.
pub(super) const HANDOFF: &str = "Finish the refund flow.\n\n!make stays red, see @src/a.rs.";

/// The only file there is to name.
pub(super) const NAMED: &str = "src/named.rs";

/// A call the surface makes of the harness.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Call {
    Send,
    Steer,
    /// A message that waits, taken back.
    Queue,
    Interrupt,
    Shell,
    Approval,
    Question,
    Permission,
    Grant,
    /// What decides the session's commands, which the surface reads for the mode it shows.
    Permissions,
    PermissionMode,
    StopJobs,
    /// A button of a widget.
    Widget,
    /// The work of a command.
    Command,
    /// Where a session belongs, asked before its first prompt.
    Place,
    /// Another session, started or brought back.
    Open,
    /// What a session says at the moment it is put on screen.
    Watch,
    /// The part of its log before what is loaded.
    History,
    /// The presentation settings of a workspace. They are read on the spot, so this call
    /// blocks its thread, and is only for a test that has others.
    Presentation,
    /// Putting away a session that another one took the place of. The last one is closed
    /// when the surface is gone, and goes straight through.
    Close,
    ConfigWrite,
    /// How the last turn ended, which is also whether the session is idle.
    Outcome,
    /// What finishes the arguments of a command.
    Completions,
    /// What finishes the name of a file.
    Files,
    /// The text of a row of a page, which is read when the row is opened.
    Detail,
    /// What sessions that are not on screen have to tell.
    News,
    /// The lists of the sessions there are.
    Library,
    /// The end of a session that is not on screen.
    StopSession,
    /// The machine of a session that was cut off.
    Reach,
    /// The message that a session writes for whoever goes on with its work.
    Handoff,
}

#[derive(Clone, Debug, Default)]
struct Gate {
    made: usize,
    held: bool,
    refusal: Option<String>,
}

#[derive(Debug, Default)]
struct State {
    gates: HashMap<Call, Gate>,
    /// Set once the test is over, so that nothing is left blocking a thread.
    over: bool,
}

impl State {
    fn holds(&self, call: Call) -> bool {
        !self.over && self.gates.get(&call).is_some_and(|gate| gate.held)
    }
}

/// Which calls wait, and how often each was made. Every one goes straight through until
/// it is held.
#[derive(Debug, Default)]
pub(super) struct Gates(watch::Sender<State>);

impl Gates {
    fn change(&self, call: Call, change: impl FnOnce(&mut Gate)) {
        self.0
            .send_modify(|state| change(state.gates.entry(call).or_default()));
    }

    /// Keep every `call` from here on waiting.
    pub(super) fn hold(&self, call: Call) {
        self.change(call, |gate| {
            *gate = Gate {
                held: true,
                ..Gate::default()
            }
        });
    }

    /// Let `call` go on to what it comes to.
    pub(super) fn let_go(&self, call: Call) {
        self.change(call, |gate| gate.held = false);
    }

    /// Let `call` come back as refused, for `why`.
    pub(super) fn refuse(&self, call: Call, why: &str) {
        self.change(call, |gate| {
            gate.held = false;
            gate.refusal = Some(why.to_owned());
        });
    }

    pub(super) fn let_all_go(&self) {
        self.0.send_modify(|state| state.over = true);
    }

    /// How often `call` was made since it was held.
    pub(super) fn made(&self, call: Call) -> usize {
        self.0.borrow().gates.get(&call).map_or(0, |gate| gate.made)
    }

    /// Make `call`: wait while it is held, and come back with whether it is refused.
    pub(super) async fn pass(&self, call: Call) -> Result<()> {
        self.change(call, |gate| gate.made += 1);
        let mut gates = self.0.subscribe();
        let state = gates
            .wait_for(|state| !state.holds(call))
            .await
            .expect("the gates outlive what waits at them");
        match state.gates.get(&call).and_then(|gate| gate.refusal.clone()) {
            Some(why) => Err(Error::Invalid(why)),
            None => Ok(()),
        }
    }

    /// Make `call` and block the thread it is made on, as one that reads a file does.
    pub(super) fn block(&self, call: Call) {
        self.change(call, |gate| gate.made += 1);
        while self.0.borrow().holds(call) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().expect("the record is not poisoned")
}

/// A host that is as slow as its [`Gates`] say.
pub(super) struct SlowHost {
    pub(super) gates: Arc<Gates>,
    /// What went through, in order.
    did: Arc<Mutex<Vec<String>>>,
    /// Every session opened so far, the first one first.
    opened: Mutex<Vec<Arc<SlowSession>>>,
    /// What each session that was started new was to be.
    pub(super) created: Mutex<Vec<CreateOpts>>,
    /// Those of the session's plugins, which somebody else can have it load again.
    pub(super) commands: Mutex<Vec<Arc<SlashCommandEntry>>>,
    statuses: Vec<Arc<dyn StatusContribution>>,
    /// Whether the first prompt moves its session to a new worktree.
    pub(super) moves: Mutex<bool>,
    /// What the next session to be opened has behind it.
    pub(super) log: Mutex<Vec<Event>>,
    /// What sessions that are not on screen have to tell, until it is told.
    pub(super) news: Mutex<Vec<String>>,
    /// Whether its machine cannot be reached, which the next try to do so ends.
    pub(super) cut_off: Mutex<bool>,
}

impl SlowHost {
    pub(super) fn new(gates: Arc<Gates>, commands: Vec<Arc<SlashCommandEntry>>) -> Self {
        Self {
            gates,
            did: Arc::default(),
            opened: Mutex::default(),
            created: Mutex::default(),
            commands: Mutex::new(commands),
            statuses: vec![Arc::new(Beat::default())],
            moves: Mutex::default(),
            log: Mutex::default(),
            news: Mutex::default(),
            cut_off: Mutex::default(),
        }
    }

    /// What went through, in order.
    pub(super) fn did(&self) -> Vec<String> {
        lock(&self.did).clone()
    }

    /// The session opened at `index`.
    pub(super) fn session(&self, index: usize) -> Arc<SlowSession> {
        Arc::clone(&lock(&self.opened)[index])
    }

    fn open(&self) -> Opened {
        let mut opened = lock(&self.opened);
        let tree = FakeTree::of([]);
        tree.has_logged(std::mem::take(&mut lock(&self.log)));
        let session = Arc::new(SlowSession {
            id: SessionId::new(format!("session-{}", opened.len())),
            tree,
            gates: Arc::clone(&self.gates),
            did: Arc::clone(&self.did),
            mode: Mutex::default(),
            title: Mutex::default(),
            shown: AtomicBool::default(),
            ended: Mutex::default(),
            widgets: Mutex::default(),
            sent: Mutex::default(),
        });
        opened.push(Arc::clone(&session));
        Opened::new(session)
    }
}

#[async_trait]
impl Sessions for SlowHost {
    async fn create(&self, opts: CreateOpts) -> Result<Opened> {
        self.gates.pass(Call::Open).await?;
        lock(&self.created).push(opts);
        Ok(self.open())
    }

    async fn resume(&self, _: ResumeOpts) -> Result<Opened> {
        self.gates.pass(Call::Open).await?;
        Ok(self.open())
    }

    async fn list(&self, _: ListFilter) -> Result<Listing> {
        Ok(Listing::default())
    }

    fn models(&self) -> Vec<String> {
        Vec::new()
    }

    async fn fork(&self, _: ForkOpts) -> Result<Forked> {
        Err(Error::Invalid("this host forks nothing".to_owned()))
    }

    async fn close(&self, session: Arc<dyn SessionHandle>, _: EndReason) -> Result<()> {
        let shown = lock(&self.opened).last().map(|session| session.id());
        if shown != Some(session.id()) {
            self.gates.pass(Call::Close).await?;
        }
        lock(&self.did).push(format!("close {}", session.id()));
        Ok(())
    }

    async fn leave(&self, session: Arc<dyn SessionHandle>, _: EndReason) -> Result<()> {
        let left = self.gates.pass(Call::Close).await;
        // The one way it goes wrong is that nobody answers.
        left.map_err(|why| Error::Timeout(why.to_string()))?;
        lock(&self.did).push(format!("leave {}", session.id()));
        Ok(())
    }
}

#[async_trait]
impl SessionControl for SlowHost {
    async fn before_first_send(&self, _: &Arc<dyn SessionHandle>) -> Result<Placed> {
        self.gates.pass(Call::Place).await?;
        Ok(match *lock(&self.moves) {
            true => Placed::Moved {
                opened: self.open(),
                note: "working in a new worktree".to_owned(),
            },
            false => Placed::Kept { note: None },
        })
    }

    fn is_cut_off(&self) -> bool {
        *lock(&self.cut_off)
    }

    /// The machine is there before its session is, as with a real one.
    async fn reconnect(&self, _: &SessionId, may_ask: bool) -> Result<Reconnected> {
        lock(&self.did).push(format!("reach {may_ask}"));
        *lock(&self.cut_off) = false;
        self.gates.pass(Call::Reach).await?;
        Ok(Reconnected::Opened(self.open()))
    }

    async fn news(&self) -> Vec<String> {
        let _ = self.gates.pass(Call::News).await;
        std::mem::take(&mut *lock(&self.news))
    }
}

/// One other session, which runs whatever is asked of it.
#[async_trait]
impl SessionLibrary for SlowHost {
    async fn running(&self) -> Result<Vec<RunningSession>> {
        self.gates.pass(Call::Library).await?;
        let other = SessionId::new("other");
        let since = "2026-01-01T00:00:00.000Z";
        let other = RunningSession::new(other, "/work/api", RunningState::Idle, since);
        Ok(vec![other.with_title(Some("Rate limiter".to_owned()))])
    }

    async fn stored(&self) -> Result<StoredList> {
        self.gates.pass(Call::Library).await?;
        Ok(StoredList::default())
    }

    async fn mark_seen(&self, _: &SessionId) -> Result<()> {
        Ok(())
    }

    async fn rename(&self, _: &SessionId, name: &str) -> Result<String> {
        Ok(name.to_owned())
    }

    async fn export(&self, _: &SessionId, _: ExportRequest) -> Result<PathBuf> {
        Err(Error::Invalid("nothing here exports one".to_owned()))
    }

    async fn deletion(&self, _: &SessionId) -> Result<Deletion> {
        Err(Error::Invalid("nothing here deletes one".to_owned()))
    }

    async fn delete(&self, _: &Deletion) -> Result<Deleted> {
        Err(Error::Invalid("nothing here deletes one".to_owned()))
    }

    async fn archive(&self, _: &SessionId, _: bool) -> Result<bool> {
        Ok(true)
    }

    async fn stop(&self, _: &SessionId) -> Result<()> {
        self.gates.pass(Call::StopSession).await
    }

    async fn preview(&self, _: &SessionId) -> Result<Preview> {
        Err(Error::Invalid("nothing is looked at here".to_owned()))
    }

    async fn search(&self, _: SessionQuery) -> Result<SearchStream> {
        self.gates.pass(Call::Library).await?;
        Ok(Box::pin(futures::stream::empty()))
    }

    async fn usage(&self, _: UsageQuery) -> Result<UsageStream> {
        self.gates.pass(Call::Library).await?;
        Ok(Box::pin(futures::stream::empty()))
    }

    async fn around(&self, _: &SessionId, _: u64) -> Result<HistoryPage> {
        Err(Error::Invalid("nothing is looked at here".to_owned()))
    }

    async fn send(&self, _: &SessionId, _: Input) -> Result<()> {
        Err(Error::Invalid("nothing is sent here".to_owned()))
    }

    async fn start(&self, _: servo_agent_sdk::NewSession, _: &str) -> Result<SessionId> {
        Err(Error::Invalid("nothing is started here".to_owned()))
    }
}

/// The lines with the permission mode on them, which is what these tests see change.
pub(super) fn shows_the_mode() -> Presentation {
    let mut presentation = Presentation::default();
    let mode = RowTemplate::parse("{permission_mode}").expect("a template");
    if let Row::Parts { right, .. } = &mut presentation.rows.statusline {
        right.insert(0, RowEntry::Template(mode));
    }
    presentation
}

impl SessionSurfaces for SlowHost {
    fn presentation(&self, _: &Path) -> Presentation {
        self.gates.block(Call::Presentation);
        shows_the_mode()
    }

    fn reloaded(&self, session: &Arc<dyn SessionHandle>) {
        lock(&self.did).push(format!("reloaded {}", session.id()));
    }

    fn slash_commands(&self, _: &Arc<dyn SessionHandle>) -> Option<Vec<Arc<SlashCommandEntry>>> {
        Some(lock(&self.commands).clone())
    }

    fn statuses(&self, _: &Arc<dyn SessionHandle>) -> Option<Vec<Arc<dyn StatusContribution>>> {
        Some(self.statuses.clone())
    }
}

/// A status that is never the same twice, so every pass of the clock asks for a frame:
/// frames that stop are a loop that stopped, not a screen with nothing new on it.
#[derive(Default)]
struct Beat(std::sync::atomic::AtomicUsize);

impl StatusContribution for Beat {
    fn id(&self) -> &str {
        "beat"
    }

    fn status(&self) -> Option<String> {
        let beat = self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(format!("beat {beat}"))
    }
}

/// The user config, which only takes what an "always" answer writes.
pub(super) struct SlowConfig(pub(super) Arc<Gates>);

#[async_trait]
impl ThemeAdmin for SlowConfig {
    async fn themes(&self) -> Result<ThemeList> {
        Ok(ThemeList::default())
    }

    async fn theme(&self, name: &str) -> Result<Theme> {
        Err(Error::Invalid(format!("no theme is named {name}")))
    }
}

#[async_trait]
impl ConfigAdmin for SlowConfig {
    async fn config_list(&self) -> Result<Vec<ConfigEntry>> {
        Ok(Vec::new())
    }

    async fn config_get(&self, _: &str) -> Result<Option<serde_json::Value>> {
        Ok(None)
    }

    async fn config_set(&self, _: &str, _: &str) -> Result<ConfigChange> {
        Err(Error::Invalid("this config sets nothing".to_owned()))
    }

    async fn config_unset(&self, _: &str) -> Result<ConfigChange> {
        Err(Error::Invalid("this config unsets nothing".to_owned()))
    }

    async fn config_set_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        key: &str,
        _: &str,
    ) -> Result<ConfigChange> {
        self.0.pass(Call::ConfigWrite).await?;
        Ok(ConfigChange::new(key, ConfigApply::Reload).with_changed(true))
    }

    async fn config_unset_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        _: &str,
    ) -> Result<ConfigChange> {
        Err(Error::Invalid("this config unsets nothing".to_owned()))
    }
}

/// A [`FakeTree`] behind the host's gates.
pub(super) struct SlowSession {
    id: SessionId,
    pub(super) tree: Arc<FakeTree>,
    gates: Arc<Gates>,
    did: Arc<Mutex<Vec<String>>>,
    pub(super) mode: Mutex<PermissionMode>,
    pub(super) title: Mutex<Option<String>>,
    /// Whether the surface has asked for it to be put on screen.
    shown: AtomicBool,
    ended: Mutex<bool>,
    pub(super) widgets: Mutex<Vec<ShownWidget>>,
    /// The prompts it was sent.
    pub(super) sent: Mutex<Vec<Input>>,
}

impl SlowSession {
    /// Say no more, as a session does whose host is gone.
    pub(super) fn ends(&self) {
        *lock(&self.ended) = true;
        self.tree.falls_silent();
    }

    fn does(&self, what: impl Into<String>) {
        lock(&self.did).push(what.into());
    }
}

#[async_trait]
impl SessionRef for SlowSession {
    fn id(&self) -> SessionId {
        self.id.clone()
    }

    fn title(&self) -> Option<String> {
        lock(&self.title).clone()
    }

    fn depth(&self) -> u8 {
        0
    }

    /// One that does not exist: a workspace is what a surface reads settings for.
    fn cwd(&self) -> Option<PathBuf> {
        Some(PathBuf::from("/slow/project"))
    }

    fn activity(&self) -> Activity {
        let activity = self.tree.activity();
        let ended = activity.ended || *lock(&self.ended);
        activity.with_ended(ended)
    }

    fn standing(&self) -> Standing {
        self.tree.standing()
    }

    fn background(&self) -> Option<Arc<dyn BackgroundProcesses>> {
        Some(Arc::new(SlowJobs {
            jobs: self.tree.background()?,
            gates: Arc::clone(&self.gates),
            did: Arc::clone(&self.did),
        }))
    }
}

#[async_trait]
impl SessionOps for SlowSession {
    async fn spawn(&self, spec: ChildSpec) -> Result<Spawned> {
        self.tree.spawn(spec).await
    }

    async fn agents(&self) -> Result<Vec<AgentInfo>> {
        self.tree.agents().await
    }

    async fn agent(&self, id: &str) -> Result<Option<Arc<dyn ChildHandle>>> {
        self.tree.agent(id).await
    }

    fn agent_load(&self) -> AgentLoad {
        self.tree.agent_load()
    }

    async fn complete(&self, _typed: &str) -> Result<Completions> {
        self.gates.pass(Call::Files).await?;
        Ok(Completions::new(vec![Completion::new(NAMED, "")]))
    }
}

#[async_trait]
impl SessionDriver for SlowSession {
    async fn ask(&self, task: &str) -> Result<String> {
        self.tree.ask(task).await
    }

    async fn send(&self, input: Input) -> Result<TurnId> {
        // A session is at work from the moment it is handed a prompt, and says so to
        // whoever waits for it to be idle.
        self.tree.turn.send_replace(true);
        if let Err(refused) = self.gates.pass(Call::Send).await {
            self.tree.turn.send_replace(false);
            return Err(refused);
        }
        self.does(format!("send {}", input.text));
        lock(&self.sent).push(input.clone());
        self.tree.send(input).await
    }

    async fn steer(&self, input: Input) -> Result<Delivery> {
        self.gates.pass(Call::Steer).await?;
        self.does(format!("steer {}", input.text));
        Ok(Delivery::Steered(TurnId::new("turn")))
    }

    async fn handoff(&self, next: &str, to: &HandoffTo) -> Result<HandoffDraft> {
        let to = match to {
            HandoffTo::Agent { name, .. } | HandoffTo::Workflow { name, .. } => name,
            _ => "a new session",
        };
        self.does(format!("write {next:?} to {to}"));
        self.gates.pass(Call::Handoff).await.map_err(|why| {
            // What a model that is not there comes to.
            Error::Other(why.to_string())
        })?;
        Ok(HandoffDraft::new(HANDOFF, false))
    }

    async fn take_queued(&self, id: &QueueId) -> Result<Input> {
        self.gates.pass(Call::Queue).await?;
        self.does(format!("take {id}"));
        self.tree.take_queued(id).await
    }

    fn widgets(&self) -> Vec<ShownWidget> {
        lock(&self.widgets).clone()
    }

    async fn press_widget(&self, widget: &str, id: &str) -> Result<WidgetAnswer> {
        self.gates.pass(Call::Widget).await?;
        self.does(format!("press {id} of {widget}"));
        let mut answer = WidgetAnswer::default();
        answer.text = Some("Asked again".to_owned());
        Ok(answer)
    }

    async fn run_shell(&self, command: &str) -> Result<CallId> {
        self.gates.pass(Call::Shell).await?;
        self.does(format!("run {command}"));
        self.tree.run_shell(command).await
    }

    async fn interrupt(&self) -> Result<()> {
        self.gates.pass(Call::Interrupt).await?;
        self.does("interrupt");
        self.tree.finish_turn(TurnReason::Interrupted);
        Ok(())
    }

    async fn resolve_approval(&self, id: &ApprovalId, decision: ApprovalDecision) -> Result<()> {
        self.gates.pass(Call::Approval).await?;
        self.does(format!("{id} {}", decision.as_str()));
        Ok(())
    }

    async fn resolve_question(&self, id: &QuestionId, reply: QuestionReply) -> Result<()> {
        self.gates.pass(Call::Question).await?;
        self.does(format!("{id} {reply:?}"));
        Ok(())
    }

    async fn resolve_permission(&self, id: &PermissionId, answer: PermissionAnswer) -> Result<()> {
        self.gates.pass(Call::Permission).await?;
        self.does(format!("{id} {answer:?}"));
        Ok(())
    }

    async fn resolve_grant(&self, id: &GrantId, decision: GrantDecision) -> Result<()> {
        self.gates.pass(Call::Grant).await?;
        self.does(format!("{id} {}", decision.as_str()));
        Ok(())
    }

    async fn resolve_permission_always(
        &self,
        id: &PermissionId,
        patterns: Vec<PermissionPattern>,
        write: BoxFuture<'static, Result<()>>,
    ) -> Result<()> {
        let answer = match write.await {
            Ok(()) => PermissionAnswer::Always(patterns),
            Err(_) => PermissionAnswer::Session(patterns),
        };
        self.resolve_permission(id, answer).await
    }

    async fn permissions(&self) -> Result<PermissionReport> {
        self.gates.pass(Call::Permissions).await?;
        let mut report = PermissionReport::default();
        report.mode = *lock(&self.mode);
        Ok(report)
    }

    async fn set_permission_mode(&self, mode: PermissionMode) -> Result<()> {
        self.gates.pass(Call::PermissionMode).await?;
        self.does(format!("mode {}", mode.as_str()));
        *lock(&self.mode) = mode;
        self.tree
            .commit(CommittedPayload::PermissionModeChanged { mode });
        Ok(())
    }

    async fn subscribe(&self, since: Option<u64>) -> Result<EventStream> {
        self.tree.subscribe(since).await
    }

    async fn watch(&self, from: WatchFrom) -> Result<Watched> {
        // `/new` asks the one on screen what it holds, which puts nothing there.
        if !self.shown.swap(true, Ordering::Relaxed) {
            self.gates.pass(Call::Watch).await?;
        }
        self.tree.watch(from).await
    }

    async fn history(&self, before: u64, limit: usize) -> Result<HistoryPage> {
        self.gates.pass(Call::History).await?;
        self.tree.history(before, limit).await
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        self.tree.snapshot().await
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        let outcome = self.tree.wait_idle().await?;
        self.gates.pass(Call::Outcome).await?;
        Ok(outcome)
    }

    async fn set_model(&self, spec: &str) -> Result<ModelInfo> {
        self.tree.set_model(spec).await
    }
}

/// The jobs of the tree, which stop behind the host's gates.
struct SlowJobs {
    jobs: Arc<dyn BackgroundProcesses>,
    gates: Arc<Gates>,
    did: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl BackgroundProcesses for SlowJobs {
    async fn start(&self, id: &str, argv: &[String], cwd: &Path) -> Result<BackgroundStatus> {
        self.jobs.start(id, argv, cwd).await
    }

    async fn status(&self, id: &str) -> Option<BackgroundStatus> {
        self.jobs.status(id).await
    }

    async fn wait(&self, id: &str, timeout: Option<Duration>) -> Result<BackgroundStatus> {
        self.jobs.wait(id, timeout).await
    }

    async fn wake(&self, selector: BackgroundWake) -> Result<()> {
        self.jobs.wake(selector).await
    }

    fn set_wake_listener(&self, listener: Option<BackgroundWakeListener>) {
        self.jobs.set_wake_listener(listener);
    }

    async fn kill(&self, id: &str) -> Result<BackgroundStatus> {
        self.jobs.kill(id).await
    }

    async fn retry_reap(&self, id: &str) -> Result<BackgroundStatus> {
        self.jobs.retry_reap(id).await
    }

    fn active_ids(&self) -> Vec<String> {
        self.jobs.active_ids()
    }

    fn unverified(&self) -> Vec<BackgroundUnverified> {
        self.jobs.unverified()
    }

    async fn stop_all(&self) -> Result<()> {
        self.gates.pass(Call::StopJobs).await?;
        lock(&self.did).push("stop jobs".to_owned());
        self.jobs.stop_all().await
    }

    fn set_log_cap(&self, bytes: u64) {
        self.jobs.set_log_cap(bytes);
    }
}
