//! A session with agents, jobs, and a turn, each going for as long as a test says.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use servo_agent_plugin_sdk::protocol::ExecOutcome;
use servo_agent_plugin_sdk::{
    Activity, AgentInfo, AgentLoad, AgentOutcome, AgentSent, AgentState, ApprovalDecision,
    ApprovalId, BackgroundProcesses, BackgroundStatus, BackgroundUnverified, BackgroundWake,
    BackgroundWakeListener, CallId, ChangeSet, ChangeView, ChildHandle, ChildSpec,
    CommittedPayload, ContentPart, Delivery, Error, Event, EventStream, FileDiff, HistoryPage,
    ModelInfo, Moment, MsgId, PermissionAnswer, PermissionId, PermissionMode, PermissionReport,
    QuestionId, QuestionReply, QueueId, Result, SessionDriver, SessionId, SessionOps, SessionRef,
    SessionSnapshot, Spawned, SpendingReport, Standing, StoppedBy, StreamItem, TransientPayload,
    TurnId, TurnOutcome, TurnReason, WatchFrom, Watched, Withdrawal,
};
use tokio::sync::{mpsc, watch};

use crate::app::App;
use crate::queue::fake::FakeQueue;
use crate::view::{self, Settled, View};

fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().expect("the record is not poisoned")
}

/// A committed event at `seq`.
pub(crate) fn event(seq: u64, payload: CommittedPayload) -> Event {
    Event::committed(seq, "1970-01-01T00:00:00.000Z", payload)
}

/// A line someone said, at `seq`.
pub(crate) fn said(seq: u64, text: &str) -> Event {
    event(
        seq,
        CommittedPayload::UserMessage {
            keyed: Vec::new(),
            typed: None,
            drafted: false,
            msg_id: MsgId::from(format!("m{seq}")),
            content: vec![ContentPart::Text {
                text: text.to_owned(),
            }],
            steered: false,
            queue_id: None,
        },
    )
}

/// The whole surface as it is drawn.
pub(crate) fn frame(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a buffer");
    let mut settled = Settled::default();
    terminal
        .draw(|frame| settled = view::draw(frame, &View::from(&*app)))
        .expect("the frame renders");
    app.settle(settled);
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            let row: String = (0..width).map(|x| buffer[(x, y)].symbol()).collect();
            row.trim_end().to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// An agent in `state`, `depth` below the session.
pub(crate) fn agent(id: &str, label: &str, state: AgentState) -> AgentInfo {
    AgentInfo::new(id, label, format!("the task of {label}"), state)
        .with_depth(1 + id.matches('.').count() as u8)
}

pub(crate) struct FakeAgent {
    pub(crate) info: Mutex<AgentInfo>,
    log: Mutex<Vec<Event>>,
    /// The stream of whoever watches its session, while it has one open.
    watched: Mutex<Option<mpsc::UnboundedSender<StreamItem>>>,
    pub(crate) sent: Mutex<Vec<String>>,
    /// Why it takes no message and does not stop, when it does not.
    pub(crate) refuses: Mutex<Option<String>>,
    /// Why its log cannot be read, when it cannot.
    pub(crate) unread: Mutex<Option<String>>,
    /// Whether it ends once it is told to.
    pub(crate) stops: watch::Sender<bool>,
}

impl FakeAgent {
    /// Commit `event`, to its log and to whoever watches.
    pub(crate) fn commit(&self, event: Event) {
        lock(&self.log).push(event.clone());
        if let Some(watched) = &*lock(&self.watched) {
            let _ = watched.send(StreamItem::Event {
                event: Box::new(event),
                queued_at_unix_us: None,
            });
        }
    }

    /// End it in `state`, which closes its session.
    pub(crate) fn end(&self, state: AgentState) {
        lock(&self.info).state = state;
        *lock(&self.watched) = None;
    }

    fn refusal(&self) -> Result<()> {
        match &*lock(&self.refuses) {
            Some(why) => Err(Error::Invalid(why.clone())),
            None => Ok(()),
        }
    }
}

#[async_trait]
impl ChildHandle for FakeAgent {
    async fn info(&self) -> AgentInfo {
        lock(&self.info).clone()
    }

    async fn send(&self, message: &str) -> Result<AgentSent> {
        self.refusal()?;
        lock(&self.sent).push(message.to_owned());
        let mut info = lock(&self.info);
        Ok(match info.state {
            AgentState::Queued => AgentSent::Queued,
            AgentState::Running => AgentSent::Delivered,
            _ => {
                info.state = AgentState::Running;
                AgentSent::Continued
            }
        })
    }

    async fn stop(&self) -> Result<AgentInfo> {
        self.refusal()?;
        let _ = self.stops.subscribe().wait_for(|stops| *stops).await;
        if self.info().await.state.is_live() {
            self.end(AgentState::Stopped);
        }
        Ok(self.info().await)
    }

    async fn wait(&self) -> Result<AgentOutcome> {
        std::future::pending().await
    }

    async fn events(&self) -> Result<Vec<Event>> {
        match &*lock(&self.unread) {
            Some(why) => Err(Error::Other(why.clone())),
            None => Ok(lock(&self.log).clone()),
        }
    }

    async fn subscribe(&self, since: Option<u64>) -> Result<EventStream> {
        if lock(&self.info).state != AgentState::Running {
            return Err(Error::Invalid("it has no open session".to_owned()));
        }
        let (watched, mut events) = mpsc::unbounded_channel();
        *lock(&self.watched) = Some(watched);
        let missed: Vec<StreamItem> = lock(&self.log)
            .iter()
            .filter(|event| event.seq() > since)
            .map(|event| StreamItem::Event {
                event: Box::new(event.clone()),
                queued_at_unix_us: None,
            })
            .collect();
        let live = futures::stream::poll_fn(move |cx| events.poll_recv(cx));
        Ok(Box::pin(futures::stream::iter(missed).chain(live)))
    }
}

/// The newest `limit` events of `log` before the one numbered `before`.
pub(crate) fn page(log: &[Event], before: u64, limit: usize) -> HistoryPage {
    let end = log.partition_point(|event| event.seq().is_some_and(|seq| seq < before));
    let start = end.saturating_sub(limit);
    HistoryPage::new(log[start..end].to_vec(), start > 0)
}

/// The session the agents are below.
/// One view of a [`FakeTree`]: the set and how each of its files differs.
pub(crate) type Compared = std::result::Result<(ChangeSet, Vec<FileDiff>), String>;

pub(crate) struct FakeTree {
    pub(crate) id: Mutex<SessionId>,
    agents: Mutex<Vec<Arc<FakeAgent>>>,
    pub(crate) jobs: Arc<AtomicUsize>,
    /// Whether a turn is running.
    pub(crate) turn: watch::Sender<bool>,
    /// Why the agents cannot be listed, when they cannot.
    pub(crate) unlisted: Mutex<Option<String>>,
    /// What it was asked to do, in order: a prompt as it was sent, and a command the
    /// person ran behind the `!` they typed it with.
    pub(crate) took: Mutex<Vec<String>>,
    /// The words of those that it was told are names.
    pub(crate) named: Mutex<Vec<String>>,
    /// The files that came with them.
    pub(crate) files: Mutex<Vec<String>>,
    /// What a subscription replays before it goes quiet.
    pub(crate) log: Mutex<Vec<Event>>,
    /// What a surface that joins it is told besides the log.
    pub(crate) moment: Mutex<Moment>,
    /// The model it says it is on, and where it says it works.
    pub(crate) model: Mutex<String>,
    pub(crate) cwd: Mutex<Option<PathBuf>>,
    /// The streams of whoever watches it, for what is committed from here on.
    watched: Mutex<Vec<mpsc::UnboundedSender<StreamItem>>>,
    /// The `seq` of the next event committed from here on.
    seq: AtomicU64,
    /// What it says changed: each view there is, with its files and how each differs, or
    /// why it cannot be given.
    pub(crate) changes: Mutex<Vec<(ChangeView, Compared)>>,
    /// What it says was spent, or why it cannot say.
    pub(crate) spent: Mutex<std::result::Result<Option<SpendingReport>, String>>,
    /// How a turn that is over ended.
    pub(crate) ends: Mutex<TurnReason>,
    /// Why it cannot say how a turn ended, when it cannot.
    pub(crate) unsaid: Mutex<Option<String>>,
    /// How a command of the person's ends, or none when nothing is said of it at all.
    pub(crate) exits: Mutex<Option<ExecOutcome>>,
    /// Why it takes no prompt, when it does not.
    pub(crate) refuses: Mutex<Option<String>>,
    /// Every call made of it that a test can hold, in the order it heard of them.
    pub(crate) heard: Arc<Mutex<Vec<String>>>,
    /// The calls it sits on, each until the test says what it comes to.
    slow: Arc<Slow>,
    pub(crate) mode: Mutex<PermissionMode>,
    /// How many surfaces show it and what is left in it, for one that runs in a process of
    /// its own.
    pub(crate) hosted: Mutex<Option<(usize, Standing)>>,
    pub(crate) ended: AtomicBool,
    /// What waits in it, for one that can say so.
    pub(crate) queue: Mutex<Option<FakeQueue>>,
    /// Whether a message waits for the provider's key before its turn reads it.
    pub(crate) needs_a_key: AtomicBool,
    /// Whether a message is in the list even when it waits for no turn, as that of a session
    /// in a process of its own is.
    pub(crate) lists_all: AtomicBool,
    /// The message that a turn was accepted for and has not read, and its name in the list.
    opening: Mutex<Option<(String, Option<QueueId>)>>,
    /// The models it offers each time it is asked, and it reloads as often as it has some.
    pub(crate) offers: Mutex<Vec<servo_agent_plugin_sdk::ModelOffers>>,
    /// The newest run of a workflow in it.
    pub(crate) run: Mutex<Option<servo_agent_plugin_sdk::WorkflowRun>>,
}

type Slow = Mutex<Vec<(String, watch::Sender<Option<Result<()>>>)>>;

/// Hear of `call`, and answer once the test lets it.
async fn answered(heard: &Mutex<Vec<String>>, slow: &Slow, call: String) -> Result<()> {
    let held = lock(slow)
        .iter()
        .find(|(name, _)| *name == call)
        .map(|(_, answer)| answer.subscribe());
    lock(heard).push(call);
    let Some(mut held) = held else {
        return Ok(());
    };
    let answer = held.wait_for(Option::is_some).await;
    answer
        .expect("the session outlives its calls")
        .clone()
        .expect("it is answered")
}

impl FakeTree {
    /// Run it in a process of its own, where `surfaces` show it. Something was sent to it,
    /// and `empty` is whether that is done.
    pub(crate) fn in_its_own_process(&self, surfaces: usize, empty: bool) {
        let standing = Standing::default().with_used(true).with_empty(empty);
        *lock(&self.hosted) = Some((surfaces, standing));
    }

    /// The same for one that was opened, and that nothing was done in.
    pub(crate) fn in_its_own_process_unused(&self) {
        *lock(&self.hosted) = Some((1, Standing::default().with_empty(true)));
    }

    pub(crate) fn of(agents: impl IntoIterator<Item = AgentInfo>) -> Arc<Self> {
        let tree = Self {
            id: Mutex::new(SessionId::new("tree")),
            agents: Mutex::default(),
            jobs: Arc::default(),
            turn: watch::Sender::new(false),
            unlisted: Mutex::default(),
            offers: Mutex::default(),
            run: Mutex::default(),
            took: Mutex::default(),
            named: Mutex::default(),
            files: Mutex::default(),
            log: Mutex::default(),
            moment: Mutex::default(),
            model: Mutex::default(),
            cwd: Mutex::default(),
            watched: Mutex::default(),
            seq: AtomicU64::new(1000),
            changes: Mutex::default(),
            spent: Mutex::new(Ok(None)),
            ends: Mutex::new(TurnReason::Completed),
            unsaid: Mutex::default(),
            exits: Mutex::new(Some(ExecOutcome::new(1, "").with_exit_code(Some(0)))),
            refuses: Mutex::default(),
            heard: Arc::default(),
            slow: Arc::default(),
            mode: Mutex::default(),
            hosted: Mutex::default(),
            ended: AtomicBool::default(),
            queue: Mutex::default(),
            needs_a_key: AtomicBool::default(),
            lists_all: AtomicBool::default(),
            opening: Mutex::default(),
        };
        for info in agents {
            tree.add(info);
        }
        Arc::new(tree)
    }

    /// Have `log` behind it, and go on from there.
    pub(crate) fn has_logged(&self, log: Vec<Event>) {
        let last = log.last().and_then(Event::seq).unwrap_or(0);
        self.seq.store(last + 1, Ordering::SeqCst);
        *lock(&self.log) = log;
    }

    /// Sit on `call` from now on, until [`FakeTree::answers`] says what it comes to.
    pub(crate) fn sits_on(&self, call: &str) {
        lock(&self.slow).push((call.to_owned(), watch::Sender::new(None)));
    }

    /// Answer every `call` it sits on, and any made later.
    pub(crate) fn answers(&self, call: &str, answer: Result<()>) {
        for (name, held) in lock(&self.slow).iter() {
            if name == call {
                held.send_replace(Some(answer.clone()));
            }
        }
    }

    pub(crate) fn heard(&self) -> Vec<String> {
        lock(&self.heard).clone()
    }

    async fn hears(&self, call: String) -> Result<()> {
        answered(&self.heard, &self.slow, call).await
    }

    /// Commit `payload` to whoever watches.
    pub(crate) fn commit(&self, payload: CommittedPayload) {
        self.tells(event(self.seq.fetch_add(1, Ordering::SeqCst), payload));
    }

    fn tells(&self, event: Event) {
        for watched in lock(&self.watched).iter() {
            let _ = watched.send(StreamItem::Event {
                event: Box::new(event.clone()),
                queued_at_unix_us: None,
            });
        }
    }

    /// Say nothing any more to whoever is listening, as a session that was closed does.
    pub(crate) fn falls_silent(&self) {
        lock(&self.watched).clear();
    }

    /// Change what waits, for one that says what does, and say so.
    fn queues<T>(&self, change: impl FnOnce(&mut FakeQueue) -> T) -> T {
        let mut held = lock(&self.queue);
        let queue = held.as_mut().expect("this session says what waits");
        let out = change(queue);
        let (queue, unsent) = queue.listed();
        self.tells(Event::transient(TransientPayload::QueueChanged {
            queue,
            unsent,
        }));
        out
    }

    /// The message `id` will not be sent.
    fn withdraws(&self, id: &QueueId, why: Withdrawal) -> Result<servo_agent_plugin_sdk::Input> {
        let taken = lock(&self.queue).as_mut().and_then(|queue| queue.take(id));
        let taken = taken.ok_or_else(|| Error::Invalid(format!("{id} is no longer waiting")))?;
        self.commit(CommittedPayload::MessageWithdrawn {
            queue_id: id.clone(),
            why,
        });
        self.queues(|_| ());
        Ok(taken)
    }

    /// Somebody else sends `input`, which waits for the running turn to end.
    pub(crate) fn hears_from_elsewhere(&self, input: servo_agent_plugin_sdk::Input) -> QueueId {
        let turn = self.next_turn();
        self.queues(|queue| queue.waits(input, turn))
    }

    /// Somebody else takes the message `id`.
    pub(crate) fn loses(&self, id: &str) {
        let taken = self.withdraws(&QueueId::new(id), Withdrawal::Taken);
        taken.expect("it waited");
    }

    /// What waits for a turn, the next to be read first.
    pub(crate) fn waiting(&self) -> Vec<String> {
        lock(&self.queue)
            .as_ref()
            .map_or_else(Vec::new, FakeQueue::texts)
    }

    fn next_turn(&self) -> TurnId {
        TurnId::new(format!("turn_{}", self.seq.fetch_add(1, Ordering::SeqCst)))
    }

    /// End the turn that is running, and begin the one of the message to be read next.
    pub(crate) fn reads_the_next(&self) {
        self.finish_turn(TurnReason::Completed);
        let Some((waits, input)) = self.queues(FakeQueue::next) else {
            return;
        };
        self.turn.send_replace(true);
        self.commit(CommittedPayload::UserMessage {
            keyed: Vec::new(),
            typed: None,
            drafted: false,
            msg_id: MsgId::from(format!("read-{}", waits.id)),
            content: vec![ContentPart::Text { text: input.text }],
            steered: false,
            queue_id: Some(waits.id),
        });
        self.commit(CommittedPayload::TurnStarted {
            turn_id: waits.turn_id,
        });
    }

    /// Read the message that the turn was accepted for, and begin.
    pub(crate) fn begins(&self) {
        let opening = lock(&self.opening).take();
        if let Some((text, queue_id)) = opening {
            if let Some(id) = &queue_id {
                self.queues(|queue| queue.take(id));
            }
            self.commit(CommittedPayload::UserMessage {
                keyed: Vec::new(),
                typed: None,
                drafted: false,
                msg_id: MsgId::from(format!("m{}", self.seq.load(Ordering::SeqCst))),
                content: vec![ContentPart::Text { text }],
                steered: false,
                queue_id,
            });
        }
        self.commit(CommittedPayload::TurnStarted {
            turn_id: TurnId::new("turn"),
        });
    }

    /// End the turn that is running as `reason`.
    pub(crate) fn finish_turn(&self, reason: TurnReason) {
        self.begins();
        self.finishes(reason, None);
    }

    /// End the turn that was accepted as `reason`, with its message in no log.
    pub(crate) fn ends_unread(&self, reason: TurnReason, stopped_by: Option<StoppedBy>) {
        let (_, queue_id) = lock(&self.opening).take().expect("a message waits");
        if let Some(id) = queue_id {
            let why = match reason {
                TurnReason::Interrupted => Withdrawal::Interrupted,
                _ => Withdrawal::Refused,
            };
            self.withdraws(&id, why).expect("it waited");
        }
        self.begins();
        self.finishes(reason, stopped_by);
    }

    /// Accept a turn for `input`, whoever sent it.
    pub(crate) fn accepts(&self, input: servo_agent_plugin_sdk::Input) {
        self.turn.send_replace(true);
        let text = input.text.clone();
        let listed = self.lists_all.load(Ordering::SeqCst);
        let turn = TurnId::new("turn");
        let id = listed.then(|| self.queues(|queue| queue.waits(input, turn)));
        *lock(&self.opening) = Some((text, id));
        if lock(&self.queue).is_some() && !self.needs_a_key.load(Ordering::SeqCst) {
            self.begins();
        }
    }

    fn finishes(&self, reason: TurnReason, stopped_by: Option<StoppedBy>) {
        *lock(&self.ends) = reason;
        self.commit(CommittedPayload::TurnFinished {
            turn_id: TurnId::new("turn"),
            reason,
            stopped_by,
        });
        self.turn.send_replace(false);
    }

    pub(crate) fn add(&self, info: AgentInfo) -> Arc<FakeAgent> {
        let agent = Arc::new(FakeAgent {
            info: Mutex::new(info),
            log: Mutex::default(),
            watched: Mutex::default(),
            sent: Mutex::default(),
            refuses: Mutex::default(),
            unread: Mutex::default(),
            stops: watch::Sender::new(true),
        });
        lock(&self.agents).push(Arc::clone(&agent));
        agent
    }

    pub(crate) fn get(&self, id: &str) -> Arc<FakeAgent> {
        lock(&self.agents)
            .iter()
            .find(|agent| lock(&agent.info).id == id)
            .cloned()
            .expect("the test made this agent")
    }

    fn infos(&self) -> Vec<AgentInfo> {
        lock(&self.agents)
            .iter()
            .map(|agent| lock(&agent.info).clone())
            .collect()
    }
}

#[async_trait]
impl SessionRef for FakeTree {
    fn id(&self) -> SessionId {
        self.id.lock().expect("not poisoned").clone()
    }

    fn depth(&self) -> u8 {
        0
    }

    fn model(&self) -> String {
        lock(&self.model).clone()
    }

    fn cwd(&self) -> Option<PathBuf> {
        lock(&self.cwd).clone()
    }

    fn activity(&self) -> Activity {
        Activity::default()
            .with_busy(*self.turn.borrow())
            .with_ended(self.ended.load(Ordering::SeqCst))
            .with_surfaces(lock(&self.hosted).map(|(surfaces, _)| surfaces))
    }

    fn standing(&self) -> Standing {
        lock(&self.hosted).map_or_else(Standing::default, |(_, standing)| standing)
    }

    fn background(&self) -> Option<Arc<dyn BackgroundProcesses>> {
        Some(Arc::new(Jobs {
            running: Arc::clone(&self.jobs),
            heard: Arc::clone(&self.heard),
            slow: Arc::clone(&self.slow),
        }))
    }
}

#[async_trait]
impl SessionOps for FakeTree {
    async fn models(&self, _refresh: bool) -> Result<servo_agent_plugin_sdk::ModelOffers> {
        let mut offers = lock(&self.offers);
        match offers.is_empty() {
            true => Err(Error::Other("this session offers no models".into())),
            false => Ok(offers.remove(0)),
        }
    }

    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(Error::Other("this session starts no children".into()))
    }

    async fn agents(&self) -> Result<Vec<AgentInfo>> {
        match &*lock(&self.unlisted) {
            Some(why) => Err(Error::Other(why.clone())),
            None => Ok(self.infos()),
        }
    }

    async fn agent(&self, id: &str) -> Result<Option<Arc<dyn ChildHandle>>> {
        Ok(lock(&self.agents)
            .iter()
            .find(|agent| lock(&agent.info).id == id)
            .map(|agent| Arc::clone(agent) as Arc<dyn ChildHandle>))
    }

    fn agent_load(&self) -> AgentLoad {
        let count = |state| {
            self.infos()
                .iter()
                .filter(|agent| agent.state == state)
                .count()
        };
        AgentLoad::new(count(AgentState::Running), count(AgentState::Queued))
    }
}

#[async_trait]
impl SessionDriver for FakeTree {
    async fn workflow(&self) -> Result<Option<servo_agent_plugin_sdk::WorkflowLook>> {
        let run = lock(&self.run).clone();
        Ok(Some(servo_agent_plugin_sdk::WorkflowLook::new(run)))
    }

    async fn stop_workflow(&self) -> Result<bool> {
        lock(&self.heard).push("stop workflow".to_owned());
        Ok(true)
    }

    async fn change_views(&self) -> Result<Vec<ChangeView>> {
        Ok(lock(&self.changes)
            .iter()
            .map(|(view, _)| view.clone())
            .filter(|view| !matches!(view, ChangeView::Agent { .. }))
            .collect())
    }

    async fn changes(&self, view: &ChangeView) -> Result<ChangeSet> {
        lock(&self.heard).push(format!("changes {view:?}"));
        match lock(&self.changes).iter().find(|(each, _)| each == view) {
            Some((_, Ok((set, _)))) => Ok(set.clone()),
            Some((_, Err(why))) => Err(Error::Other(why.clone())),
            None => Err(Error::Invalid("there is no such view".to_owned())),
        }
    }

    async fn file_changes(&self, set: &ChangeSet, file: usize, _around: u32) -> Result<FileDiff> {
        let path = &set.files[file].path;
        lock(&self.heard).push(format!("file {path}"));
        // It is the file of that name in the set that was given, not in the newest one.
        lock(&self.changes)
            .iter()
            .filter(|(view, _)| *view == set.view)
            .filter_map(|(_, compared)| compared.as_ref().ok())
            .find_map(|(set, diffs)| {
                let at = set.files.iter().position(|file| file.path == *path)?;
                diffs.get(at).cloned()
            })
            .ok_or_else(|| Error::Other(format!("{path} cannot be read any more")))
    }

    async fn spending_report(&self) -> Result<Option<SpendingReport>> {
        lock(&self.spent).clone().map_err(Error::Other)
    }

    async fn ask(&self, _task: &str) -> Result<String> {
        Err(Error::Other("this session takes no tasks".into()))
    }

    async fn send(&self, input: servo_agent_plugin_sdk::Input) -> Result<TurnId> {
        if let Some(why) = &*lock(&self.refuses) {
            return Err(Error::Invalid(why.clone()));
        }
        let runs = *self.turn.borrow();
        let held = lock(&self.slow).iter().any(|(call, _)| *call == input.text);
        if held {
            let was_said = lock(&self.queue).is_some();
            // It is no more at rest than one that has begun.
            self.turn.send_replace(runs || was_said);
            let taken = self.hears(input.text.clone()).await;
            if taken.is_err() && was_said && !runs {
                self.turn.send_replace(false);
            }
            taken?;
        }
        let names = input.expand.iter();
        lock(&self.named).extend(names.map(|name| input.text[name.clone()].to_owned()));
        let files = input.attachments.iter();
        lock(&self.files).extend(files.map(|file| file.name().to_owned()));
        lock(&self.took).push(input.text.clone());
        if runs && lock(&self.queue).is_some() {
            let turn = self.next_turn();
            self.queues(|queue| queue.waits(input, turn.clone()));
            return Ok(turn);
        }
        self.accepts(input);
        Ok(TurnId::new("turn"))
    }

    async fn steer(&self, input: servo_agent_plugin_sdk::Input) -> Result<Delivery> {
        self.hears(format!("steer {}", input.text)).await?;
        if !*self.turn.borrow() {
            return self.send(input).await.map(Delivery::Queued);
        }
        let names = input.expand.iter();
        lock(&self.named).extend(names.map(|name| input.text[name.clone()].to_owned()));
        let files = input.attachments.iter();
        lock(&self.files).extend(files.map(|file| file.name().to_owned()));
        lock(&self.took).push(input.text);
        Ok(Delivery::Steered(TurnId::new("turn")))
    }

    async fn resolve_approval(&self, id: &ApprovalId, decision: ApprovalDecision) -> Result<()> {
        self.hears(format!("{id} {}", decision.as_str())).await
    }

    async fn resolve_question(&self, id: &QuestionId, reply: QuestionReply) -> Result<()> {
        self.hears(format!("{id} {reply:?}")).await
    }

    async fn resolve_permission(&self, id: &PermissionId, answer: PermissionAnswer) -> Result<()> {
        self.hears(format!("{id} {answer:?}")).await
    }

    async fn permissions(&self) -> Result<PermissionReport> {
        self.hears("permissions".to_owned()).await?;
        let mut report = PermissionReport::default();
        report.mode = *lock(&self.mode);
        Ok(report)
    }

    async fn set_permission_mode(&self, mode: PermissionMode) -> Result<()> {
        self.hears(format!("mode {mode:?}")).await?;
        *lock(&self.mode) = mode;
        Ok(())
    }

    async fn run_shell(&self, command: &str) -> Result<CallId> {
        self.hears(format!("!{command}")).await?;
        if *self.turn.borrow() {
            return Err(Error::Other("a turn is running".into()));
        }
        lock(&self.took).push(format!("!{command}"));
        let shell_id = CallId::new(format!("shell-{}", lock(&self.took).len()));
        let outcome = lock(&self.exits).clone();
        if let Some(outcome) = outcome {
            self.commit(CommittedPayload::ShellStarted {
                shell_id: shell_id.clone(),
                command: command.to_owned(),
                timeout_s: 120,
            });
            self.commit(CommittedPayload::ShellFinished {
                shell_id: shell_id.clone(),
                msg_id: MsgId::from(format!("{}-said", shell_id.as_str())),
                command: command.to_owned(),
                outcome,
            });
        }
        Ok(shell_id)
    }

    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        let replayed = lock(&self.log)
            .clone()
            .into_iter()
            .map(|event| StreamItem::Event {
                event: Box::new(event),
                queued_at_unix_us: None,
            });
        let (watched, mut events) = mpsc::unbounded_channel();
        lock(&self.watched).push(watched);
        let live = futures::stream::poll_fn(move |cx| events.poll_recv(cx));
        Ok(Box::pin(futures::stream::iter(replayed).chain(live)))
    }

    async fn take_queued(&self, id: &QueueId) -> Result<servo_agent_plugin_sdk::Input> {
        self.hears(format!("take {id}")).await?;
        self.withdraws(id, Withdrawal::Taken)
    }

    async fn drop_queued(&self, id: &QueueId) -> Result<()> {
        self.hears(format!("drop {id}")).await?;
        self.withdraws(id, Withdrawal::Dropped).map(drop)
    }

    async fn send_unsent(&self, id: &QueueId) -> Result<TurnId> {
        self.hears(format!("send {id}")).await?;
        if !lock(&self.queue)
            .as_ref()
            .is_some_and(|queue| queue.is_unsent(id))
        {
            return Err(Error::Invalid(format!("{id} is no longer waiting")));
        }
        if *self.turn.borrow() {
            let turn = self.next_turn();
            self.queues(|queue| queue.again(id, turn.clone()));
            return Ok(turn);
        }
        let input = self
            .queues(|queue| queue.take(id))
            .expect("it was not sent");
        self.send(input).await
    }

    async fn watch(&self, from: WatchFrom) -> Result<Watched> {
        let WatchFrom::Newest(limit) = from else {
            return Err(Error::Invalid("it is only joined at its end".to_owned()));
        };
        self.hears("watch".to_owned()).await?;
        let log = lock(&self.log).clone();
        let mut moment = lock(&self.moment).clone();
        if let Some(queue) = &*lock(&self.queue) {
            (moment.queue, moment.unsent) = queue.listed();
        }
        moment.page = page(&log, u64::MAX, limit);
        moment.position = log.last().and_then(Event::seq).unwrap_or(0);
        let (watched, mut events) = mpsc::unbounded_channel();
        lock(&self.watched).push(watched);
        let live = futures::stream::poll_fn(move |cx| events.poll_recv(cx));
        Ok(Watched::new(moment, Box::pin(live)))
    }

    async fn history(&self, before: u64, limit: usize) -> Result<HistoryPage> {
        self.hears("history".to_owned()).await?;
        Ok(page(&lock(&self.log), before, limit))
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        Ok(SessionSnapshot::default())
    }

    async fn interrupt(&self) -> Result<()> {
        self.hears("interrupt".to_owned()).await?;
        if lock(&self.opening).is_some() && self.needs_a_key.load(Ordering::SeqCst) {
            self.ends_unread(TurnReason::Interrupted, None);
        }
        self.turn.send_replace(false);
        Ok(())
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        let _ = self.turn.subscribe().wait_for(|running| !running).await;
        if let Some(why) = &*lock(&self.unsaid) {
            return Err(Error::Other(why.clone()));
        }
        Ok(TurnOutcome::new(TurnId::new("turn"), *lock(&self.ends), ""))
    }

    async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
        Err(Error::Other("this session stays on its model".into()))
    }

    async fn reload(&self) -> Result<servo_agent_plugin_sdk::ReloadReport> {
        if lock(&self.offers).is_empty() {
            return Err(Error::Other("this session cannot be reloaded".into()));
        }
        let hash = "a".repeat(64);
        Ok(servo_agent_plugin_sdk::ReloadReport::new(
            servo_agent_plugin_sdk::Sha256Hex::new(hash.clone()),
            servo_agent_plugin_sdk::BlobRef::new(format!("sha256:{hash}")),
        ))
    }
}

/// As many running jobs as the counter says.
struct Jobs {
    running: Arc<AtomicUsize>,
    heard: Arc<Mutex<Vec<String>>>,
    slow: Arc<Slow>,
}

#[async_trait]
impl BackgroundProcesses for Jobs {
    async fn start(&self, _: &str, _: &[String], _: &Path) -> Result<BackgroundStatus> {
        Err(Error::Other("this service starts nothing".into()))
    }

    async fn status(&self, _: &str) -> Option<BackgroundStatus> {
        None
    }

    async fn wait(&self, _: &str, _: Option<Duration>) -> Result<BackgroundStatus> {
        Err(Error::Other("this service waits for nothing".into()))
    }

    async fn wake(&self, _: BackgroundWake) -> Result<()> {
        Ok(())
    }

    fn set_wake_listener(&self, _: Option<BackgroundWakeListener>) {}

    async fn kill(&self, _: &str) -> Result<BackgroundStatus> {
        Err(Error::Other("this service kills nothing".into()))
    }

    async fn retry_reap(&self, _: &str) -> Result<BackgroundStatus> {
        Err(Error::Other("this service reaps nothing".into()))
    }

    fn active_ids(&self) -> Vec<String> {
        (1..=self.running.load(Ordering::SeqCst))
            .map(|id| id.to_string())
            .collect()
    }

    fn unverified(&self) -> Vec<BackgroundUnverified> {
        Vec::new()
    }

    async fn stop_all(&self) -> Result<()> {
        answered(&self.heard, &self.slow, "stop jobs".to_owned()).await?;
        self.running.store(0, Ordering::SeqCst);
        Ok(())
    }

    fn set_log_cap(&self, _: u64) {}
}
