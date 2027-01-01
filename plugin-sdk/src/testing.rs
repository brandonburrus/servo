//! A session and a manager that answer from a script, for tests of the surfaces
//! that drive them.
//!
//! A frontend test needs a session it can send to without a provider, a store, or
//! a process. [`FakeSession`] records what it was sent and answers
//! [`wait_idle`](servo_agent_plugin_sdk::SessionHandle::wait_idle) from its script, so a
//! test can drive a surface step by step without a thread or a socket. A turn
//! the script did not plan fails the test rather than hanging it.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::protocol::Warning;
use crate::{
    AgentInfo, AgentLoad, AgentOutcome, AgentSent, AgentState, ApprovalBy, CommandGlob, PathGlob,
    PermissionAnswer, PermissionDecision, PermissionEntry, PermissionId, PermissionItem,
    PermissionKind, PermissionMode, PermissionModeSource, PermissionPattern, PermissionReport,
    PermissionVerdict, ProjectMode,
};
use crate::{
    AssistantBlock, BlobRef, ChildHandle, CommittedPayload, ContentPart, Event, FinishReason,
    MsgId, PluginRef, QuestionId, QuestionReply, ReqId, SessionDriver, SessionId, SessionMeta,
    SessionOps, SessionRef, SessionSnapshot, SessionStatus, Sha256Hex, TransientPayload, TurnId,
    TurnReason, Usage,
};
use crate::{
    ChildSpec, CreateOpts, EndReason, Error, EventStream, HistoryPage, ListFilter, Listing,
    ModelInfo, Moment, Opened, Result, ResumeOpts, ResumeTarget, SessionControl, SessionHandle,
    SessionSurfaces, Sessions, Spawned, StreamItem, TurnOutcome, WatchFrom, Watched,
};
use async_trait::async_trait;
use futures::future::BoxFuture;
use futures::stream::{self, BoxStream, StreamExt};
use tokio::sync::{Notify, broadcast};

/// Names the next [`FakeSession`], so two opened in one test are two sessions.
static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// Now, as a live stream item says when it was queued.
fn now_unix_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| u64::try_from(since.as_micros()).unwrap_or(u64::MAX))
        .unwrap_or_default()
}

/// The newest `limit` of `events` that come before the one numbered `before`.
fn page_before(events: &[Event], before: u64, limit: usize) -> HistoryPage {
    let end = events.partition_point(|event| event.seq().is_some_and(|seq| seq < before));
    let start = end.saturating_sub(limit);
    HistoryPage::new(events[start..end].to_vec(), start > 0)
}

/// Folds committed events into the snapshot [`FakeSession::snapshot`] returns.
///
/// The SDK does not own log folding, so the host or test harness supplies it;
/// the real implementation is `servo_agent_core::fold`.
pub type Fold = fn(Vec<Event>) -> SessionSnapshot;

/// One turn a [`FakeSession`] was started with.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct FakeTurn {
    /// What was sent.
    pub input: String,
    /// The text the turn answers with.
    pub reply: String,
    /// Why it ends.
    pub reason: TurnReason,
}

impl FakeTurn {
    /// A turn that answers `reply` and completes.
    #[must_use]
    pub fn new(input: impl Into<String>, reply: impl Into<String>) -> Self {
        Self {
            input: input.into(),
            reply: reply.into(),
            reason: TurnReason::Completed,
        }
    }

    /// The same turn, ending because it was interrupted.
    #[must_use]
    pub fn interrupted(mut self) -> Self {
        self.reason = TurnReason::Interrupted;
        self
    }

    with_fields!(with_reason => reason: TurnReason);
}

/// A turn a [`FakeSession`] was sent and has not finished yet.
///
/// The script is turned into these at send time, so a send the script cannot answer
/// fails the surface that made it instead of the finish a test would never reach.
/// They are a queue because a frontend may send twice before the first turn ends,
/// and each reply belongs to the send that asked for it.
#[derive(Debug)]
struct InFlight {
    id: TurnId,
    reply: String,
    reason: TurnReason,
}

/// What decides a [`FakeSession`]'s commands, kept the way a real session keeps it.
#[derive(Debug, Default)]
struct Permissions {
    report: PermissionReport,
    /// The mode the project asks for. A report names it only while the session is
    /// on another.
    project_mode: Option<ProjectMode>,
    /// The questions asked and not answered.
    pending: Vec<PendingPermission>,
    resolved: Vec<(PermissionId, PermissionAnswer)>,
    /// What every change fails with, when a test needs a log that cannot be written.
    refusal: Option<String>,
}

#[derive(Debug)]
struct PendingPermission {
    id: PermissionId,
    /// Whether an answer may outlast the line, and whether an `allow` entry would
    /// settle it.
    memorable: bool,
    always: bool,
}

impl Permissions {
    /// Follow the questions a log asks and settles.
    fn follow(&mut self, payload: &CommittedPayload) {
        match payload {
            CommittedPayload::PermissionRequested {
                permission_id,
                items,
                unreadable,
                ..
            } => {
                let memorable =
                    unreadable.is_none() && items.iter().all(|item| item.suggested.is_some());
                self.pending.push(PendingPermission {
                    id: permission_id.clone(),
                    memorable,
                    always: memorable && items.iter().all(PermissionItem::can_be_always),
                });
            }
            CommittedPayload::PermissionResolved { permission_id, .. } => {
                self.pending.retain(|asked| asked.id != *permission_id);
            }
            _ => {}
        }
    }

    fn refused(&self) -> Result<()> {
        self.refusal
            .clone()
            .map_or(Ok(()), |message| Err(Error::Other(message)))
    }

    /// Refuse an answer that the question named `id` cannot take.
    fn check(&self, id: &PermissionId, answer: &PermissionAnswer) -> Result<()> {
        self.refused()?;
        let Some(asked) = self.pending.iter().find(|asked| asked.id == *id) else {
            return Err(Error::Invalid(format!("no permission {id} is pending")));
        };
        let refuse = |why: &str| Err(Error::Invalid(format!("permission {id} {why}")));
        let (PermissionAnswer::Session(patterns) | PermissionAnswer::Always(patterns)) = answer
        else {
            return Ok(());
        };
        if !asked.memorable || patterns.is_empty() {
            return refuse("can only be refused or allowed once");
        }
        if matches!(answer, PermissionAnswer::Always(_)) && !asked.always {
            return refuse("would not be settled by an allow entry");
        }
        for pattern in patterns {
            match pattern.kind {
                PermissionKind::Command => CommandGlob::parse(&pattern.pattern).map(|_| ())?,
                PermissionKind::File => PathGlob::parse(&pattern.pattern).map(|_| ())?,
                _ => return refuse("is of a kind that this fake does not know"),
            }
        }
        Ok(())
    }

    /// Take `answer` to the question named `id`, and give back what the log then
    /// holds.
    fn resolve(
        &mut self,
        id: &PermissionId,
        answer: PermissionAnswer,
    ) -> Result<Vec<CommittedPayload>> {
        self.check(id, &answer)?;
        let mut typed = Vec::new();
        let (decision, reason, patterns) = match &answer {
            PermissionAnswer::Deny { reason, keyed, .. } => {
                typed.clone_from(keyed);
                (PermissionDecision::Deny, reason.clone(), &[][..])
            }
            PermissionAnswer::Once => (PermissionDecision::Once, None, &[][..]),
            PermissionAnswer::Session(patterns) => {
                (PermissionDecision::Session, None, &patterns[..])
            }
            PermissionAnswer::Always(patterns) => (PermissionDecision::Always, None, &patterns[..]),
            _ => {
                return Err(Error::Invalid(
                    "this fake does not know that answer".to_owned(),
                ));
            }
        };
        let mut recorded = vec![CommittedPayload::PermissionResolved {
            permission_id: id.clone(),
            answer: decision,
            by: ApprovalBy::User,
            reason,
            keyed: typed,
        }];
        for pattern in patterns {
            if decision == PermissionDecision::Always {
                self.report.entries.push(PermissionEntry::new(
                    pattern.clone(),
                    PermissionVerdict::Allow,
                    None,
                ));
            } else if !self.report.answers.contains(pattern) {
                self.report.answers.push(pattern.clone());
                recorded.push(CommittedPayload::PermissionRemembered {
                    kind: pattern.kind,
                    pattern: pattern.pattern.clone(),
                    access: pattern.access,
                });
            }
        }
        self.resolved.push((id.clone(), answer));
        Ok(recorded)
    }

    /// Drop the answers spelled `pattern`, or all of them, and give back what the
    /// log then holds with how many there were.
    fn forget(&mut self, pattern: Option<&str>) -> Result<(usize, Vec<CommittedPayload>)> {
        self.refused()?;
        // A command is compared with single spaces between its words, and a path as
        // it was written.
        let wanted = pattern.map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "));
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.report.answers)
            .into_iter()
            .partition(|answer| {
                wanted.is_none()
                    || wanted.as_ref() == Some(&answer.pattern)
                    || pattern == Some(answer.pattern.as_str())
            });
        self.report.answers = kept;
        let recorded = match pattern {
            None if gone.is_empty() => Vec::new(),
            None => vec![CommittedPayload::PermissionForgotten {
                kind: None,
                pattern: None,
                access: None,
            }],
            Some(_) => gone
                .iter()
                .map(|answer| CommittedPayload::PermissionForgotten {
                    kind: Some(answer.kind),
                    pattern: Some(answer.pattern.clone()),
                    access: answer.access,
                })
                .collect(),
        };
        Ok((gone.len(), recorded))
    }
}

/// An agent a [`FakeSession`] was asked to start: it records what it is told and
/// ends when the test says so.
#[derive(Debug)]
pub struct FakeAgent {
    spec: ChildSpec,
    outcome: Mutex<AgentOutcome>,
    sent: Mutex<Vec<String>>,
    changed: Notify,
}

impl FakeAgent {
    /// What it was started with.
    #[must_use]
    pub fn spec(&self) -> &ChildSpec {
        &self.spec
    }

    /// What it was told since, oldest first.
    #[must_use]
    pub fn sent(&self) -> Vec<String> {
        FakeSession::lock(&self.sent).clone()
    }

    /// End it in `state`, answering `answer`.
    pub fn finish(&self, state: AgentState, answer: Option<&str>) {
        {
            let mut outcome = FakeSession::lock(&self.outcome);
            outcome.info.state = state;
            outcome.answer = answer.map(str::to_owned);
        }
        self.changed.notify_waiters();
    }

    /// Change what it reports about itself.
    pub fn edit(&self, edit: impl FnOnce(&mut AgentOutcome)) {
        edit(&mut FakeSession::lock(&self.outcome));
    }
}

#[async_trait]
impl ChildHandle for FakeAgent {
    async fn info(&self) -> AgentInfo {
        FakeSession::lock(&self.outcome).info.clone()
    }

    async fn send(&self, message: &str) -> Result<AgentSent> {
        FakeSession::lock(&self.sent).push(message.to_owned());
        let mut outcome = FakeSession::lock(&self.outcome);
        Ok(match outcome.info.state {
            AgentState::Queued => AgentSent::Queued,
            AgentState::Running => AgentSent::Delivered,
            AgentState::Limited => {
                return Err(Error::Invalid("its limit still holds".to_owned()));
            }
            _ => {
                outcome.info.state = AgentState::Running;
                AgentSent::Continued
            }
        })
    }

    async fn stop(&self) -> Result<AgentInfo> {
        if self.info().await.state.is_live() {
            self.finish(AgentState::Stopped, None);
        }
        Ok(self.info().await)
    }

    async fn wait(&self) -> Result<AgentOutcome> {
        loop {
            // Enabled before the state is read, so an ending in between is heard.
            let changed = self.changed.notified();
            futures::pin_mut!(changed);
            changed.as_mut().enable();
            {
                let outcome = FakeSession::lock(&self.outcome);
                if !outcome.info.state.is_live() {
                    return Ok(outcome.clone());
                }
            }
            changed.await;
        }
    }

    async fn events(&self) -> Result<Vec<Event>> {
        Ok(Vec::new())
    }

    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        Ok(Box::pin(stream::empty()))
    }
}

/// A session that answers from a script and records what it was asked.
#[derive(Debug)]
pub struct FakeSession {
    /// The agents it was asked to start, whose ids count from 1.
    agents: Mutex<Vec<Arc<FakeAgent>>>,
    id: SessionId,
    depth: u8,
    /// The directory a manager opened it in, which its metadata reports.
    cwd: PathBuf,
    fold: Fold,
    script: Mutex<VecDeque<FakeTurn>>,
    sent: Mutex<Vec<String>>,
    events: Arc<Mutex<Vec<Event>>>,
    live: broadcast::Sender<StreamItem>,
    turns: AtomicU64,
    /// The place the next broadcast takes: a transient's place is the only
    /// record of it, since no log can give it back.
    places: Arc<AtomicU64>,
    /// The place every broadcast took, and the record the committed ones
    /// carried: a stretch of places a reader missed is read off this, so two
    /// readers never have to agree on what the other has already seen.
    taken: Arc<Mutex<Vec<Option<u64>>>>,
    /// Held while a broadcast takes a place and sends it, so a place is the
    /// order the channel received it in.
    order: Mutex<()>,
    open: Mutex<VecDeque<InFlight>>,
    seq: AtomicU64,
    interrupts: AtomicU64,
    idle: Notify,
    last: Mutex<Option<TurnOutcome>>,
    /// Every outcome by the turn it ended, so a caller that asked for a turn
    /// another caller ended first still gets the answer it was given.
    finished: Mutex<HashMap<TurnId, TurnOutcome>>,
    model: Mutex<ModelInfo>,
    closed: Mutex<Option<EndReason>>,
    /// Set by a test that needs the wait itself to fail rather than a turn to fail
    /// under it, which is the surface reporting a session it could not read.
    fails_to_wait: Mutex<Option<String>>,
    /// The outcomes question resolutions get, in order, when a test opts into a
    /// question-capable session; unset means the handle refuses every question.
    question_replies: Mutex<Option<VecDeque<Result<()>>>>,
    /// Every resolution the handle was asked to make, in order.
    resolved_questions: Mutex<Vec<(QuestionId, QuestionReply)>>,
    permissions: Mutex<Permissions>,
}

impl FakeSession {
    /// A session with no script: every turn it is sent fails the test that sent it.
    #[must_use]
    pub fn new(fold: Fold) -> Self {
        Self::with_script(fold, [])
    }

    /// A session that answers the turns in `script`, in order.
    pub fn with_script(fold: Fold, script: impl IntoIterator<Item = FakeTurn>) -> Self {
        let (live, _) = broadcast::channel(64);
        Self {
            id: SessionId::from(format!(
                "01J{:022}",
                NEXT_ID.fetch_add(1, Ordering::Relaxed)
            )),
            depth: 0,
            cwd: PathBuf::from("/fake"),
            fold,
            script: Mutex::new(script.into_iter().collect()),
            sent: Mutex::new(Vec::new()),
            events: Arc::new(Mutex::new(Vec::new())),
            live,
            turns: AtomicU64::new(0),
            places: Arc::new(AtomicU64::new(1)),
            taken: Arc::new(Mutex::new(Vec::new())),
            order: Mutex::new(()),
            open: Mutex::new(VecDeque::new()),
            seq: AtomicU64::new(1),
            interrupts: AtomicU64::new(0),
            idle: Notify::new(),
            last: Mutex::new(None),
            finished: Mutex::new(HashMap::new()),
            model: Mutex::new(ModelInfo {
                provider: "fake".to_owned(),
                model: "fake".to_owned(),
                api: "chat_completions".to_owned(),
            }),
            closed: Mutex::new(None),
            agents: Mutex::default(),
            fails_to_wait: Mutex::new(None),
            question_replies: Mutex::new(None),
            resolved_questions: Mutex::new(Vec::new()),
            permissions: Mutex::default(),
        }
    }

    /// Let the handle resolve questions with `outcomes`, in order.
    ///
    /// A test that calls this opts into a question-capable session. Each call to
    /// `resolve_question` consumes the next outcome and records the question and
    /// reply it was given. Without this the handle refuses every question, as a
    /// frontend that cannot ask the owner does.
    #[must_use]
    pub fn answering_questions(self, outcomes: impl IntoIterator<Item = Result<()>>) -> Self {
        *Self::lock(&self.question_replies) = Some(outcomes.into_iter().collect());
        self
    }

    /// Every question resolution the handle was asked to make, in order.
    #[must_use]
    pub fn resolved_questions(&self) -> Vec<(QuestionId, QuestionReply)> {
        Self::lock(&self.resolved_questions).clone()
    }

    /// The same session, deciding its commands by `report`.
    ///
    /// Committing a `permission.requested` makes it a question the handle can
    /// answer. An answer, a forgotten one, and a new mode are committed and change
    /// what [`permissions`](SessionDriver::permissions) reports, as they do in a real
    /// session.
    #[must_use]
    pub fn with_permissions(self, report: PermissionReport) -> Self {
        {
            let mut permissions = Self::lock(&self.permissions);
            permissions.project_mode.clone_from(&report.project_mode);
            permissions.report = report;
        }
        self
    }

    /// Fail every change to the permissions with `message`: the mode, forgetting,
    /// and answers.
    pub fn refusing_permissions(&self, message: impl Into<String>) {
        Self::lock(&self.permissions).refusal = Some(message.into());
    }

    /// Every permission answer the handle took, in order. One it refused is not
    /// here.
    #[must_use]
    pub fn resolved_permissions(&self) -> Vec<(PermissionId, PermissionAnswer)> {
        Self::lock(&self.permissions).resolved.clone()
    }

    /// The same session, sitting `depth` below the one that started it.
    #[must_use]
    pub fn at_depth(mut self, depth: u8) -> Self {
        self.depth = depth;
        self
    }

    /// The same session, opened in `cwd`.
    #[must_use]
    pub fn in_dir(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = cwd.into();
        self
    }

    /// The directory a manager opened it in.
    #[must_use]
    pub fn cwd(&self) -> PathBuf {
        self.cwd.clone()
    }

    /// Add turns to the end of its script, for a test that opens a session
    /// before it knows what it will ask.
    pub fn extend(&self, turns: impl IntoIterator<Item = FakeTurn>) {
        Self::lock(&self.script).extend(turns);
    }

    /// The same session, starting on `model` as `provider/model`.
    #[must_use]
    pub fn on_model(self, model: impl Into<String>) -> Self {
        let spec = model.into();
        let (provider, model) = spec
            .split_once('/')
            .map_or(("fake", spec.as_str()), |(provider, model)| {
                (provider, model)
            });
        *self.model.lock().unwrap_or_else(PoisonError::into_inner) = ModelInfo {
            provider: provider.to_owned(),
            model: model.to_owned(),
            api: "chat_completions".to_owned(),
        };
        // A session opened on a model is one whose log says so, which is the
        // switch a snapshot and a listing read the model from. A builder that has
        // not opened the log yet says it in the event it opens with instead.
        self.commit_switch_if_open();
        self
    }

    /// Everything sent to it, in order.
    #[must_use]
    pub fn sent(&self) -> Vec<String> {
        Self::lock(&self.sent).clone()
    }

    /// How many turns were interrupted.
    #[must_use]
    pub fn interrupts(&self) -> u64 {
        self.interrupts.load(Ordering::Relaxed)
    }

    /// The reason a manager closed it with, if one did.
    #[must_use]
    pub fn closed(&self) -> Option<EndReason> {
        *Self::lock(&self.closed)
    }

    /// The same session, whose wait for a turn to end fails with `message`.
    ///
    /// A surface has two ways to lose a turn: the turn ends in an error it can
    /// read, or the session cannot be waited on at all. This is the second.
    pub fn refusing_wait(&self, message: impl Into<String>) {
        *Self::lock(&self.fails_to_wait) = Some(message.into());
    }

    /// Whether a turn is in flight.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        !Self::lock(&self.open).is_empty()
    }

    /// What a listing says about it now, which is the state a surface reads a
    /// session's row from.
    fn status(&self) -> SessionStatus {
        if self.is_busy() {
            return SessionStatus::Active;
        }
        match Self::lock(&self.last).as_ref().map(|last| &last.reason) {
            Some(TurnReason::Interrupted) => SessionStatus::Interrupted,
            Some(TurnReason::Error) => SessionStatus::Error,
            _ => SessionStatus::Idle,
        }
    }

    /// Write a committed event to the log and to whoever is subscribed.
    ///
    /// A test uses this to stand in for the session producing something between
    /// two turns.
    pub fn commit(&self, payload: CommittedPayload) {
        // The number, the log entry, and the broadcast are one step: two threads
        // that took numbers in order but published out of order would have a
        // subscriber treat the later number as its watermark and drop the earlier
        // event for good, since no lag is involved.
        let mut events = Self::lock(&self.events);
        self.commit_locked(&mut events, payload);
    }

    fn commit_locked(&self, events: &mut Vec<Event>, payload: CommittedPayload) {
        self.open_log(events);
        // Before the broadcast: whoever reads the question can answer it at once.
        Self::lock(&self.permissions).follow(&payload);
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let event = Event::committed(seq, "2026-01-01T00:00:00.000Z", payload);
        events.push(event.clone());
        // Nobody listening is the normal case between turns. It does not block, so
        // the log lock is held across it to keep the order.
        self.broadcast(StreamItem::Event {
            event: Box::new(event),
            queued_at_unix_us: Some(now_unix_us()),
        });
    }

    /// Write the `session.created` a real log opens with, if it has not been
    /// written yet.
    ///
    /// A fold reads the session — and the model a later switch changes — out of
    /// that event, so a log without one has no session at all: a snapshot would
    /// report none, and a `model.changed` would be dropped. It is written when
    /// the first event is, so the directory and model a builder set are the ones
    /// it records.
    fn open_log(&self, events: &mut Vec<Event>) {
        if !events.is_empty() {
            return;
        }
        let info = self.model_info();
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let event = Event::committed(
            seq,
            "2026-01-01T00:00:00.000Z",
            CommittedPayload::SessionCreated {
                system_prompt_layout: None,
                schema_version: crate::protocol::EVENT_SCHEMA_VERSION,
                session_id: self.id.clone(),
                parent_id: None,
                depth: self.depth,
                cwd: self.cwd.display().to_string(),
                model: info.model,
                provider: info.provider,
                api: info.api,
                executor: "local".to_owned(),
                servo_version: "fake".to_owned(),
                plugins: Vec::<PluginRef>::new(),
                system_prompt_sha256: Sha256Hex::new("0".repeat(64)),
                system_prompt_blob: BlobRef::new(""),
                reasoning_effort: None,
                forked_from: None,
                automation: None,
                purpose: None,
                handed_off_from: None,
                source: None,
                chat: false,
            },
        );
        events.push(event.clone());
        // Broadcast under the log lock, as a commit does: a reader that joined
        // before the log had opened would otherwise never be told what session it
        // is reading, and no replay can give back an event it never held.
        self.broadcast(StreamItem::Event {
            event: Box::new(event),
            queued_at_unix_us: Some(now_unix_us()),
        });
    }

    fn model_info(&self) -> ModelInfo {
        Self::lock(&self.model).clone()
    }

    fn commit_switch(&self) {
        let info = self.model_info();
        self.commit(CommittedPayload::ModelChanged {
            provider: info.provider,
            model: info.model,
            api: info.api,
            reason: crate::ModelChangeReason::Owner,
            from: None,
            error_kind: None,
        });
    }

    /// Record the model it holds now as a switch, if its log has opened.
    ///
    /// A log that has not opened yet carries the model in the event it opens
    /// with, so committing one here would open the log too early — with whatever
    /// directory and depth the builder had not been given yet.
    fn commit_switch_if_open(&self) {
        let info = self.model_info();
        let mut events = Self::lock(&self.events);
        if events.is_empty() {
            return;
        }
        self.commit_locked(
            &mut events,
            CommittedPayload::ModelChanged {
                provider: info.provider,
                model: info.model,
                api: info.api,
                reason: crate::ModelChangeReason::Owner,
                from: None,
                error_kind: None,
            },
        );
    }

    fn lock_closed(&self) -> MutexGuard<'_, Option<EndReason>> {
        Self::lock(&self.closed)
    }

    fn next_turn(&self) -> TurnId {
        TurnId::from(format!(
            "turn-{}",
            self.turns.fetch_add(1, Ordering::Relaxed)
        ))
    }

    /// Broadcast an event that is not in the log.
    pub fn transient(&self, payload: TransientPayload) {
        self.broadcast(StreamItem::Event {
            event: Box::new(Event::transient(payload)),
            queued_at_unix_us: Some(now_unix_us()),
        });
    }

    /// Broadcast one item, numbering its place in the stream.
    ///
    /// A reader accounts for the stream by place, which is how a lag can say how
    /// much of the output nothing can replay is gone without counting the event
    /// it is about to be handed. The place is kept with the record it carried:
    /// a committed event is in the log, so a reader that missed it is given it
    /// back, and a place with no record is output nothing can give back.
    fn broadcast(&self, item: StreamItem) {
        let _ordered = Self::lock(&self.order);
        let place = self.places.fetch_add(1, Ordering::Relaxed);
        debug_assert_eq!(
            u64::try_from(Self::lock(&self.taken).len()).unwrap_or(u64::MAX) + 1,
            place
        );
        Self::lock(&self.taken).push(sequence(&item));
        let _ = self.live.send(item);
    }

    /// What the channel skipped over `count` places from `first`: the records
    /// among them that the log still holds, in order, and how many places held
    /// output nothing can replay.
    ///
    /// Nothing is forgotten as it is counted, so two readers that lag at
    /// different points are both told the truth, and a gap is reported to the
    /// reader whose gap it was.
    fn skipped(
        taken: &Mutex<Vec<Option<u64>>>,
        events: &Mutex<Vec<Event>>,
        first: u64,
        count: u64,
    ) -> (Vec<StreamItem>, u64) {
        // The places are read and the log is locked as two steps, in that order:
        // a commit holds the log while it takes its place, so a reader that held
        // the places while waiting for the log would wait on a commit that is
        // waiting on it.
        let (records, lost) = {
            let taken = Self::lock(taken);
            let mut records = Vec::new();
            let mut lost = 0_u64;
            for place in first.saturating_add(1)..=first.saturating_add(count) {
                let record = usize::try_from(place)
                    .ok()
                    .and_then(|place| place.checked_sub(1))
                    .and_then(|place| taken.get(place))
                    .copied()
                    .flatten();
                match record {
                    Some(seq) => records.push(seq),
                    // A place past the end of the stream was never broadcast: it
                    // is counted as lost rather than pretending something
                    // survives it.
                    None => lost += 1,
                }
            }
            (records, lost)
        };
        let log = Self::lock(events);
        let back = log
            .iter()
            .filter(|event| event.seq().is_some_and(|seq| records.contains(&seq)))
            .cloned()
            .map(|event| StreamItem::Event {
                event: Box::new(event),
                queued_at_unix_us: None,
            })
            .collect();
        (back, lost)
    }

    /// Finish the turn in flight with the reply its script planned.
    ///
    /// A test calls this instead of waiting: it is the moment the surface would see
    /// the turn end. A send queued behind it keeps the session busy, and the next
    /// call answers that one.
    ///
    /// # Panics
    ///
    /// Panics when no turn is in flight: a script that does not plan a turn is a
    /// test that would otherwise wait for an answer it never asked for.
    pub fn finish_turn(&self) -> TurnOutcome {
        self.end(false, None)
            .expect("the session finished a turn it was never sent")
    }

    /// End a turn: the head one, or `only` when a caller knows which it is ending
    /// because more than one is in flight. `None` when there is none to end.
    ///
    /// The check and the removal are one step under the queue lock, so a caller
    /// that asked whether a turn was in flight cannot lose it to another that
    /// ended it first.
    fn end(&self, cancel: bool, only: Option<&TurnId>) -> Option<TurnOutcome> {
        // The queue lock is held until the turn's events and outcome are recorded:
        // a `wait_idle` that saw the queue empty in between would return the
        // previous turn's outcome while this one was still ending.
        let mut open = Self::lock(&self.open);
        let found = match only {
            Some(id) => open.iter().position(|turn| &turn.id == id),
            None => (!open.is_empty()).then_some(0),
        };
        let index = found?;
        let turn = open.remove(index).expect("the index was read a line above");
        let (reason, text) = if cancel {
            // The surface cancelled the turn, so the reply it would have finished
            // with never arrives.
            (TurnReason::Interrupted, String::new())
        } else {
            if !turn.reply.is_empty() {
                self.commit(CommittedPayload::ModelResponse {
                    req_id: ReqId::from(format!("req-{}", turn.id.as_str())),
                    msg_id: MsgId::from(format!("msg-{}", turn.id.as_str())),
                    blocks: vec![AssistantBlock::text(turn.reply.clone())],
                    finish_reason: FinishReason::new(FinishReason::STOP),
                    usage: Usage::default(),
                    latency_ms: 0,
                    thought_ms: None,
                    reply_blob: None,
                    reply_sha256: None,
                    interrupted: false,
                    reasoning_details: None,
                    served: None,
                    reasoning_field: None,
                });
            }
            (turn.reason, turn.reply)
        };
        self.commit(CommittedPayload::TurnFinished {
            turn_id: turn.id.clone(),
            reason,
            stopped_by: None,
        });
        let outcome = TurnOutcome::new(turn.id, reason, text);
        // Recorded under the queue lock, so a caller that found the queue
        // without this turn is certain to find its outcome too.
        Self::lock(&self.finished).insert(outcome.turn_id.clone(), outcome.clone());
        *Self::lock(&self.last) = Some(outcome.clone());
        drop(open);
        // A waiter may be waiting for this turn while a later one keeps the
        // session busy, so the wake does not wait for the queue to drain.
        self.idle.notify_waiters();
        Some(outcome)
    }

    /// End every turn still in flight, for a session that is being closed.
    ///
    /// A turn left in the queue would keep a frontend waiting on a session that
    /// takes no more of them, so each ends as interrupted: the reply it would
    /// have answered with never arrives.
    fn settle(&self) {
        while self.end(true, None).is_some() {}
    }

    fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
        value.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[async_trait]
impl SessionRef for FakeSession {
    fn id(&self) -> SessionId {
        self.id.clone()
    }

    fn depth(&self) -> u8 {
        self.depth
    }

    // The model this session would ask, which it knows before it has committed
    // anything: a session that has sent no turn has no `session.created` in its
    // log, and the surface opening it still has to name a model.
    fn model(&self) -> String {
        let info = self.model_info();
        format!("{}/{}", info.provider, info.model)
    }
}

#[async_trait]
impl SessionOps for FakeSession {
    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(Error::Invalid(
            "a fake session starts no children".to_owned(),
        ))
    }

    async fn start_child(&self, spec: ChildSpec) -> Result<Arc<dyn ChildHandle>> {
        let mut agents = Self::lock(&self.agents);
        let definition = spec.definition.as_ref().map(|held| held.name.clone());
        let label = spec.label.clone().or_else(|| definition.clone());
        let label = label.unwrap_or_else(|| "agent".to_owned());
        let mut info = AgentInfo::new(
            (agents.len() + 1).to_string(),
            label,
            spec.task.clone(),
            AgentState::Running,
        );
        info.definition = definition;
        let agent = Arc::new(FakeAgent {
            spec,
            outcome: Mutex::new(AgentOutcome::new(info, None)),
            sent: Mutex::new(Vec::new()),
            changed: Notify::new(),
        });
        agents.push(Arc::clone(&agent));
        Ok(agent)
    }

    async fn agents(&self) -> Result<Vec<AgentInfo>> {
        let started = self.started_agents();
        let mut listed = Vec::with_capacity(started.len());
        for agent in started {
            listed.push(agent.info().await);
        }
        Ok(listed)
    }

    async fn agent(&self, id: &str) -> Result<Option<Arc<dyn ChildHandle>>> {
        let index = id
            .parse::<usize>()
            .ok()
            .and_then(|number| number.checked_sub(1));
        Ok(index
            .and_then(|index| self.started_agents().get(index).cloned())
            .map(|agent| agent as Arc<dyn ChildHandle>))
    }

    fn agent_load(&self) -> AgentLoad {
        let states: Vec<AgentState> = self
            .started_agents()
            .iter()
            .map(|agent| Self::lock(&agent.outcome).info.state)
            .collect();
        let count = |state| states.iter().filter(|held| **held == state).count();
        AgentLoad::new(count(AgentState::Running), count(AgentState::Queued))
    }
}

impl FakeSession {
    /// The agents this session was asked to start, in order.
    #[must_use]
    pub fn started_agents(&self) -> Vec<Arc<FakeAgent>> {
        Self::lock(&self.agents).clone()
    }
}

#[async_trait]
impl SessionDriver for FakeSession {
    async fn ask(&self, task: &str) -> Result<String> {
        // A fake turn is answered at once: this is the whole round trip, for a
        // test that does not care when the turn ends. A test that does uses
        // `send` and `finish_turn` instead.
        let turn = self.send(crate::Input::new(task)).await?;
        // Another caller may end this turn first — an interrupt, a
        // `finish_turn` from the test thread, or the close a manager does — and
        // that is a race the script allows rather than a test that asked for
        // nothing. The turn ended either way, so the answer is the one it was
        // given.
        let ended = match self.end(false, Some(&turn)) {
            Some(ended) => ended,
            None => Self::lock(&self.finished)
                .get(&turn)
                .cloned()
                .expect("a turn out of the queue has its outcome recorded"),
        };
        Ok(ended.text)
    }

    async fn send(&self, input: crate::Input) -> Result<TurnId> {
        if !input.attachments.is_empty() {
            return Err(Error::Invalid(
                "a fake session stores no attachments".to_owned(),
            ));
        }
        let input = input.text;
        // A handle outlives the close a manager did with it, so a closed session
        // is refused here rather than accepting a turn nothing would ever end.
        //
        // The guard is held until the turn is published. Letting go of it after
        // the check would let a close land in between: it would settle the queue
        // it found, and the turn admitted after it would stay in flight for ever,
        // with a `wait_idle` behind it waiting for a turn nothing will end.
        let closing = Self::lock(&self.closed);
        if let Some(reason) = *closing {
            return Err(Error::Invalid(format!(
                "session {} is closed: {reason:?}",
                self.id
            )));
        }
        // The script is the answer to this send, so a turn it does not plan fails
        // here, in the surface that sent it, rather than hanging a test waiting for
        // a reply that was never planned.
        let turn = {
            let mut script = Self::lock(&self.script);
            match script.front() {
                Some(next) if next.input == input => {
                    script.pop_front().expect("the front was read a line above")
                }
                Some(next) => {
                    return Err(Error::Invalid(format!(
                        "session {} was sent {input:?} but its script answers {:?}",
                        self.id, next.input
                    )));
                }
                None => {
                    return Err(Error::Invalid(format!(
                        "session {} was sent {input:?} with nothing left in its script",
                        self.id
                    )));
                }
            }
        };
        let turn_id = self.next_turn();
        Self::lock(&self.sent).push(input.to_owned());
        // The queue and the log are one step: a `finish_turn` that ran between
        // the two would publish the reply before the prompt it answers, and a
        // `wait_idle` that saw the queue emptied early would take it for done.
        let mut open = Self::lock(&self.open);
        open.push_back(InFlight {
            id: turn_id.clone(),
            reply: turn.reply,
            reason: turn.reason,
        });
        // The input is in the log before the turn that answers it, as a real
        // session records it, so a subscriber sees the prompt and a folded
        // transcript holds both sides of the conversation.
        self.commit(CommittedPayload::UserMessage {
            keyed: Vec::new(),
            typed: None,
            drafted: false,
            msg_id: MsgId::from(format!("msg-user-{}", turn_id.as_str())),
            content: vec![ContentPart::Text {
                text: input.to_owned(),
            }],
            steered: false,
            queue_id: None,
        });
        self.commit(CommittedPayload::TurnStarted {
            turn_id: turn_id.clone(),
        });
        drop(open);
        drop(closing);
        Ok(turn_id)
    }

    async fn subscribe(&self, since: Option<u64>) -> Result<EventStream> {
        // The last place this reader did not see, taken together with the live
        // receiver: a broadcast between the two would take a place this reader's
        // cursor never accounted for, and the gap would then be read as output
        // that went to someone else.
        // The log, the receiver, and the last place are one step, taken in the
        // order a commit publishes them. A live-only stream starts at the log's
        // boundary rather than at zero, and reading that boundary after joining
        // would already have passed a commit whose item the receiver holds: the
        // watermark would then discard it as delivered when it never was.
        let (after, replay, joined, live) = {
            let events = Self::lock(&self.events);
            let after = since.unwrap_or_else(|| {
                events
                    .iter()
                    .rev()
                    .find_map(|event| event.seq())
                    .unwrap_or(0)
            });
            // No `since` is a frontend that wants the stream from now on; what
            // came before it is `snapshot`'s to tell it.
            let replay: Vec<StreamItem> = if since.is_some() {
                events
                    .iter()
                    .filter(|event| event.seq().is_some_and(|seq| seq > after))
                    .cloned()
                    .map(|event| StreamItem::Event {
                        event: Box::new(event),
                        queued_at_unix_us: None,
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let _ordered = Self::lock(&self.order);
            (
                after,
                replay,
                self.places.load(Ordering::Relaxed).saturating_sub(1),
                self.live.subscribe(),
            )
        };
        let taken = Arc::clone(&self.taken);
        let delivered = last_sequence(&replay).unwrap_or(after);
        let events = Arc::clone(&self.events);
        let rest: BoxStream<'static, StreamItem> = stream::unfold(
            (live, delivered, VecDeque::new(), joined),
            move |(mut live, delivered, mut backlog, read): (
                broadcast::Receiver<StreamItem>,
                u64,
                VecDeque<StreamItem>,
                u64,
            )| {
                let events = Arc::clone(&events);
                let taken = Arc::clone(&taken);
                async move {
                    let mut delivered = delivered;
                    let mut read = read;
                    loop {
                        if let Some(item) = backlog.pop_front() {
                            // A recovered record is held to the same watermark as
                            // a live one: an event handed on before this gap was
                            // recovered would otherwise arrive twice.
                            if sequence(&item).is_some_and(|seq| seq <= delivered) {
                                continue;
                            }
                            advance(&mut delivered, &item);
                            return Some((item, (live, delivered, backlog, read)));
                        }
                        match live.recv().await {
                            Ok(item) => {
                                // Reading it accounts for its place whether or
                                // not it is handed on: one the replay already
                                // carried is not lost either.
                                read += 1;
                                if sequence(&item).is_some_and(|seq| seq <= delivered) {
                                    continue;
                                }
                                advance(&mut delivered, &item);
                                return Some((item, (live, delivered, backlog, read)));
                            }
                            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                                // A reader that fell behind loses only what the log
                                // does not hold. The records among the skipped
                                // places are taken back out of the log, and only
                                // those: replaying everything newer would put a
                                // committed reply ahead of the output that survived
                                // the channel and was sent before it.
                                let (back, lost) = Self::skipped(&taken, &events, read, skipped);
                                backlog.extend(back);
                                read = read.saturating_add(skipped);
                                if lost > 0 {
                                    // Ahead of the replay: it is the notice of
                                    // what the reader is about to be handed next.
                                    backlog.push_front(StreamItem::Lagged { dropped: lost });
                                }
                            }
                            Err(broadcast::error::RecvError::Closed) => return None,
                        }
                    }
                }
            },
        )
        .boxed();
        Ok(stream::iter(replay).chain(rest).boxed())
    }

    /// The log and the stream are a real session's. Nothing is under way and nothing waits:
    /// it does not keep what it broadcast and has not committed.
    async fn watch(&self, from: WatchFrom) -> Result<Watched> {
        let events = Self::lock(&self.events).clone();
        let position = events.iter().rev().find_map(Event::seq).unwrap_or(0);
        let page = match from {
            WatchFrom::Newest(limit) => page_before(&events, u64::MAX, limit),
            WatchFrom::After(seq) if seq > position => {
                return Err(Error::Invalid(format!(
                    "the session's last event is {position}, which is before {seq}"
                )));
            }
            WatchFrom::After(seq) => {
                let after = events
                    .iter()
                    .filter(|event| event.seq() > Some(seq))
                    .count();
                page_before(&events, u64::MAX, after)
            }
        };
        // What is committed from here on is read back from the log if the stream is late.
        let stream = self.subscribe(Some(position)).await?;
        Ok(Watched::new(Moment::new(page, position), stream))
    }

    async fn history(&self, before: u64, limit: usize) -> Result<HistoryPage> {
        Ok(page_before(&Self::lock(&self.events), before, limit))
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        let mut events = Self::lock(&self.events);
        // A session nothing has happened to yet still has a log with the event
        // that says what it is.
        self.open_log(&mut events);
        Ok((self.fold)(events.clone()))
    }

    async fn permissions(&self) -> Result<PermissionReport> {
        let permissions = Self::lock(&self.permissions);
        let mut report = permissions.report.clone();
        report.project_mode = permissions
            .project_mode
            .clone()
            .filter(|project| project.mode != report.mode);
        Ok(report)
    }

    async fn set_permission_mode(&self, mode: PermissionMode) -> Result<()> {
        {
            let mut permissions = Self::lock(&self.permissions);
            permissions.refused()?;
            let chosen = permissions.report.mode_source == PermissionModeSource::Session;
            if chosen && permissions.report.mode == mode {
                return Ok(());
            }
            permissions.report.mode = mode;
            permissions.report.mode_source = PermissionModeSource::Session;
        }
        self.commit(CommittedPayload::PermissionModeChanged { mode });
        Ok(())
    }

    async fn forget_permission(&self, pattern: Option<&str>) -> Result<usize> {
        let (gone, recorded) = Self::lock(&self.permissions).forget(pattern)?;
        for payload in recorded {
            self.commit(payload);
        }
        Ok(gone)
    }

    async fn resolve_permission(
        &self,
        permission_id: &PermissionId,
        answer: PermissionAnswer,
    ) -> Result<()> {
        let recorded = Self::lock(&self.permissions).resolve(permission_id, answer)?;
        for payload in recorded {
            self.commit(payload);
        }
        Ok(())
    }

    /// Answers once `write` is done. A real session has settled the question by then: what
    /// is resolved here says how the write went.
    async fn resolve_permission_always(
        &self,
        permission_id: &PermissionId,
        patterns: Vec<PermissionPattern>,
        write: BoxFuture<'static, Result<()>>,
    ) -> Result<()> {
        let always = PermissionAnswer::Always(patterns.clone());
        Self::lock(&self.permissions).check(permission_id, &always)?;
        let answer = match write.await {
            Ok(()) => always,
            Err(_) => PermissionAnswer::Session(patterns),
        };
        self.resolve_permission(permission_id, answer).await
    }

    async fn resolve_question(&self, question_id: &QuestionId, reply: QuestionReply) -> Result<()> {
        Self::lock(&self.resolved_questions).push((question_id.clone(), reply));
        let mut replies = Self::lock(&self.question_replies);
        let Some(replies) = replies.as_mut() else {
            return Err(Error::Invalid(format!(
                "this fake session cannot resolve question {question_id}"
            )));
        };
        replies.pop_front().unwrap_or_else(|| {
            Err(Error::Invalid(format!(
                "fake session has no question outcome left for {question_id}"
            )))
        })
    }

    async fn interrupt(&self) -> Result<()> {
        self.interrupts.fetch_add(1, Ordering::Relaxed);
        // No "is it busy" first: a turn that ended in between would leave the
        // check and the end disagreeing. Ending none is the same as none to end.
        self.end(true, None);
        Ok(())
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        if let Some(message) = Self::lock(&self.fails_to_wait).clone() {
            return Err(Error::Other(message));
        }
        loop {
            let mut idle = std::pin::pin!(self.idle.notified());
            // Registered before the state is read, so a turn that ends in between
            // still wakes this wait instead of being missed.
            idle.as_mut().enable();
            if !self.is_busy()
                && let Some(outcome) = Self::lock(&self.last).clone()
            {
                return Ok(outcome);
            }
            idle.await;
        }
    }

    async fn set_model(&self, spec: &str) -> Result<ModelInfo> {
        let Some((provider, model)) = spec.split_once('/') else {
            return Err(Error::Invalid(format!("{spec} is not provider/model")));
        };
        // The closure flag is held for the whole switch, not read once at the top.
        // Let go of it and a close can land between the check and the event, so a
        // closed session records a switch; two switches that read the state and
        // then published would commit in the opposite order to the model they left
        // behind, and a fold of the log would disagree with the live session.
        let closed = self.lock_closed();
        if let Some(reason) = *closed {
            return Err(Error::Invalid(format!(
                "session {} is closed: {reason:?}",
                self.id
            )));
        }
        {
            let mut current = Self::lock(&self.model);
            // Asking for the model already in use commits nothing: a switch to
            // what a session is running on is not a change to record.
            if current.provider == provider && current.model == model {
                return Ok(current.clone());
            }
            current.provider = provider.to_owned();
            current.model = model.to_owned();
        }
        // A frontend reads a switch from the stream, so a successful one is a
        // committed event here too.
        self.commit_switch();
        let info = self.model_info();
        drop(closed);
        Ok(info)
    }
}

/// A manager that opens [`FakeSession`]s and remembers what it opened.
#[derive(Debug)]
pub struct FakeManager {
    fold: Fold,
    sessions: Mutex<Vec<Arc<FakeSession>>>,
    /// Scripts waiting for the sessions this manager will open, in order.
    scripts: Mutex<VecDeque<Vec<FakeTurn>>>,
    models: Vec<String>,
    warnings: Vec<Warning>,
    /// The message every session it opens fails its wait with, when a test needs
    /// the surface's wait failure rather than a turn's.
    fails_to_wait: Mutex<Option<String>>,
    /// The message every close fails with, when a test needs a log that could not
    /// be finished rather than a run that could not start.
    fails_to_close: Mutex<Option<String>>,
}

impl FakeManager {
    /// A manager that offers no models, opening sessions that fold their logs
    /// with `fold`.
    #[must_use]
    pub fn new(fold: Fold) -> Self {
        Self {
            fold,
            sessions: Mutex::new(Vec::new()),
            scripts: Mutex::new(VecDeque::new()),
            models: Vec::new(),
            warnings: Vec::new(),
            fails_to_wait: Mutex::new(None),
            fails_to_close: Mutex::new(None),
        }
    }

    /// The same manager, offering `models` as `provider/model`.
    #[must_use]
    pub fn offering(mut self, models: impl IntoIterator<Item = &'static str>) -> Self {
        self.models = models.into_iter().map(str::to_owned).collect();
        self
    }

    /// The same manager, giving the sessions it opens these scripts in order, so
    /// a test that drives the manager rather than a session can still script it.
    #[must_use]
    pub fn scripting<S>(mut self, scripts: impl IntoIterator<Item = S>) -> Self
    where
        S: IntoIterator<Item = FakeTurn>,
    {
        let mut queued = Mutex::new(VecDeque::new());
        for script in scripts {
            queued
                .get_mut()
                .unwrap_or_else(PoisonError::into_inner)
                .push_back(script.into_iter().collect());
        }
        self.scripts = queued;
        self
    }

    /// The same manager, reporting `warnings` with every session it opens.
    #[must_use]
    pub fn warning(mut self, message: impl Into<String>, hint: impl Into<String>) -> Self {
        self.warnings.push(Warning::new(message, hint));
        self
    }

    /// The same manager, whose sessions fail their wait with `message`.
    #[must_use]
    pub fn refusing_wait(mut self, message: impl Into<String>) -> Self {
        self.fails_to_wait = Mutex::new(Some(message.into()));
        self
    }

    /// The same manager, whose every close fails with `message`.
    #[must_use]
    pub fn refusing_close(mut self, message: impl Into<String>) -> Self {
        self.fails_to_close = Mutex::new(Some(message.into()));
        self
    }

    /// Every session it opened, in order.
    #[must_use]
    pub fn opened(&self) -> Vec<Arc<FakeSession>> {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn apply_wait_failure(&self, session: &FakeSession) {
        let asked = self
            .fails_to_wait
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(message) = asked {
            session.refusing_wait(message);
        }
    }

    fn remember(&self, session: Arc<FakeSession>) -> Arc<FakeSession> {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Arc::clone(&session));
        session
    }
}

#[async_trait]
impl Sessions for FakeManager {
    async fn create(&self, opts: CreateOpts) -> Result<Opened> {
        let script = self
            .scripts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
            .unwrap_or_default();
        let mut session = FakeSession::with_script(self.fold, script);
        if let Some(cwd) = opts.cwd {
            session = session.in_dir(cwd);
        }
        if let Some(model) = opts.model {
            session = session.on_model(model);
        }
        self.apply_wait_failure(&session);
        Ok(Opened {
            session: self.remember(Arc::new(session)),
            warnings: self.warnings.clone(),
            notes: Vec::new(),
            agent: None,
        })
    }

    async fn resume(&self, opts: ResumeOpts) -> Result<Opened> {
        let ResumeOpts {
            target, cwd, model, ..
        } = opts;
        let cwd = cwd.as_path();
        let opened = self.opened();
        let session = match target {
            // `Latest` means the newest session *in the directory asked about*.
            // A closed session is one a manager ended, so it is not a session
            // to hand back: resuming it would return a handle that refuses
            // every turn it is sent.
            ResumeTarget::Latest => opened
                .iter()
                .rev()
                .find(|session| session.cwd() == cwd && session.closed().is_none())
                .cloned(),
            ResumeTarget::Id(prefix) => {
                let mut matching = opened.iter().filter(|session| {
                    session.closed().is_none() && session.id().as_str().starts_with(&prefix)
                });
                let first = matching.next().cloned();
                if matching.next().is_some() {
                    // Two sessions answer to the prefix, so it names neither.
                    return Err(Error::Invalid(format!(
                        "{prefix} names more than one session"
                    )));
                }
                first
            }
        };
        let Some(session) = session else {
            return Err(Error::Invalid("no session to resume".to_owned()));
        };
        // Resuming opens the session on the model asked for, as the real manager
        // chooses the provider during the resume rather than after it.
        if let Some(model) = model {
            session.set_model(&model).await?;
        }
        self.apply_wait_failure(&session);
        Ok(Opened {
            session,
            warnings: self.warnings.clone(),
            notes: Vec::new(),
            agent: None,
        })
    }

    async fn list(&self, filter: ListFilter) -> Result<Listing> {
        let limit = filter.limit.unwrap_or(usize::MAX);
        let entries = self
            .opened()
            .iter()
            .rev()
            // The directory is filtered before the limit, so a limit of one asks
            // for the newest session *in that directory*, not for one only if it
            // happens to be the newest overall.
            .filter(|session| {
                filter
                    .cwd
                    .as_ref()
                    .is_none_or(|cwd| session.cwd() == *cwd)
            })
            .take(limit)
            .map(|session| {
                let info = session.model_info();
                SessionMeta::new(session.id(), session.cwd().display().to_string(), None, "2026-01-01T00:00:00.000Z".to_owned(), "2026-01-01T00:00:00.000Z".to_owned(), info.model, info.provider, info.api, None, session.depth(), None, session.status(), "fake".to_owned())
            })
            .collect();
        Ok(Listing {
            entries,
            ..Listing::default()
        })
    }

    async fn close(&self, session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()> {
        if let Some(message) = self
            .fails_to_close
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            return Err(Error::Other(message));
        }
        let id = session.id();
        let sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(found) = sessions.iter().find(|open| open.id() == id) else {
            return Err(Error::Invalid(format!("session {id} is not open")));
        };
        // The closure is recorded before the turns are settled, so a send racing
        // the close is refused rather than enqueued behind work that is ending.
        *found.lock_closed() = Some(reason);
        // The handle outlives the close, so a turn still in flight would leave
        // whoever sent it waiting on a session that takes no more of them.
        found.settle();
        Ok(())
    }
    async fn fork(&self, _opts: crate::ForkOpts) -> Result<crate::Forked> {
        Err(Error::Invalid("this manager cannot fork".to_owned()))
    }
}

impl SessionControl for FakeManager {}

impl SessionSurfaces for FakeManager {}

/// The sequence number an item carries, if it is a committed event.
fn sequence(item: &StreamItem) -> Option<u64> {
    match item {
        StreamItem::Event { event, .. } => event.seq(),
        _ => None,
    }
}

/// The last sequence number in a replay, which is where the live stream starts.
fn last_sequence(items: &[StreamItem]) -> Option<u64> {
    items.iter().rev().find_map(sequence)
}

fn advance(delivered: &mut u64, item: &StreamItem) {
    if let Some(seq) = sequence(item) {
        *delivered = (*delivered).max(seq);
    }
}

#[cfg(test)]
mod tests;
