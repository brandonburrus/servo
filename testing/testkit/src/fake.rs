//! A session and a manager that answer from a script, for tests of the surfaces
//! that drive them.
//!
//! A frontend test needs a session it can send to without a provider, a store, or
//! a process. [`FakeSession`] records what it was sent and answers
//! [`wait_idle`](servo_agent_sdk::SessionHandle::wait_idle) from its script, so a
//! test can drive a surface step by step without a thread or a socket. A turn
//! the script did not plan fails the test rather than hanging it.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use async_trait::async_trait;
use futures::stream::{self, BoxStream, StreamExt};
use servo_agent_sdk::{
    BlobRef, ContentPart, Event, EventPayload, FinishReason, MsgId, PluginRef, QuestionId,
    QuestionReply, ReqId, SessionId, SessionMeta, SessionSnapshot, SessionStatus, Sha256Hex,
    TurnId, TurnReason, Usage,
};
use servo_agent_sdk::{
    ChildSpec, CreateOpts, EndReason, Error, EventStream, ListFilter, Listing, ModelInfo, Opened,
    Result, ResumeOpts, ResumeTarget, SessionHandle, SessionManager, Spawned, StreamItem,
    TurnOutcome,
};
use tokio::sync::{Notify, broadcast};

/// Names the next [`FakeSession`], so two opened in one test are two sessions.
static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// One turn a [`FakeSession`] was started with.
#[derive(Clone, Debug)]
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

/// A session that answers from a script and records what it was asked.
#[derive(Debug)]
pub struct FakeSession {
    id: SessionId,
    depth: u8,
    /// The directory a manager opened it in, which its metadata reports.
    cwd: PathBuf,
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
}

impl FakeSession {
    /// A session with no script: every turn it is sent fails the test that sent it.
    #[must_use]
    pub fn new() -> Self {
        Self::with_script([])
    }

    /// A session that answers the turns in `script`, in order.
    pub fn with_script(script: impl IntoIterator<Item = FakeTurn>) -> Self {
        let (live, _) = broadcast::channel(64);
        Self {
            id: SessionId::from(format!(
                "01J{:022}",
                NEXT_ID.fetch_add(1, Ordering::Relaxed)
            )),
            depth: 0,
            cwd: PathBuf::from("/fake"),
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
            fails_to_wait: Mutex::new(None),
            question_replies: Mutex::new(None),
            resolved_questions: Mutex::new(Vec::new()),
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
    pub fn commit(&self, payload: EventPayload) {
        // The number, the log entry, and the broadcast are one step: two threads
        // that took numbers in order but published out of order would have a
        // subscriber treat the later number as its watermark and drop the earlier
        // event for good, since no lag is involved.
        let mut events = Self::lock(&self.events);
        self.commit_locked(&mut events, payload);
    }

    fn commit_locked(&self, events: &mut Vec<Event>, payload: EventPayload) {
        self.open_log(events);
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let event = Event::committed(seq, "2026-01-01T00:00:00.000Z", payload);
        events.push(event.clone());
        // Nobody listening is the normal case between turns. It does not block, so
        // the log lock is held across it to keep the order.
        self.broadcast(StreamItem::Event {
            event: Box::new(event),
            queued_at: Some(Instant::now()),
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
            EventPayload::SessionCreated {
                schema_version: servo_agent_core::SCHEMA_VERSION,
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
            },
        );
        events.push(event.clone());
        // Broadcast under the log lock, as a commit does: a reader that joined
        // before the log had opened would otherwise never be told what session it
        // is reading, and no replay can give back an event it never held.
        self.broadcast(StreamItem::Event {
            event: Box::new(event),
            queued_at: Some(Instant::now()),
        });
    }

    fn model_info(&self) -> ModelInfo {
        Self::lock(&self.model).clone()
    }

    fn commit_switch(&self) {
        let info = self.model_info();
        self.commit(EventPayload::ModelChanged {
            provider: info.provider,
            model: info.model,
            api: info.api,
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
            EventPayload::ModelChanged {
                provider: info.provider,
                model: info.model,
                api: info.api,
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
    pub fn transient(&self, payload: EventPayload) {
        self.broadcast(StreamItem::Event {
            event: Box::new(Event::transient(payload)),
            queued_at: Some(Instant::now()),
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
            .filter(|event| event.seq.is_some_and(|seq| records.contains(&seq)))
            .cloned()
            .map(|event| StreamItem::Event {
                event: Box::new(event),
                queued_at: None,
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
                self.commit(EventPayload::ModelResponse {
                    req_id: ReqId::from(format!("req-{}", turn.id.as_str())),
                    msg_id: MsgId::from(format!("msg-{}", turn.id.as_str())),
                    reasoning: None,
                    text: turn.reply.clone(),
                    tool_calls: Vec::new(),
                    finish_reason: FinishReason::new(FinishReason::STOP),
                    usage: Usage::default(),
                    latency_ms: 0,
                    thought_ms: None,
                    raw_blob: BlobRef::new(""),
                    interrupted: false,
                    reasoning_details: None,
                    served: None,
                    reasoning_field: None,
                });
            }
            (turn.reason, turn.reply)
        };
        self.commit(EventPayload::TurnFinished {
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

impl Default for FakeSession {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl SessionHandle for FakeSession {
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

    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(Error::Invalid(
            "a fake session starts no children".to_owned(),
        ))
    }

    async fn ask(&self, task: &str) -> Result<String> {
        // A fake turn is answered at once: this is the whole round trip, for a
        // test that does not care when the turn ends. A test that does uses
        // `send` and `finish_turn` instead.
        let turn = self.send(task).await?;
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

    async fn send(&self, input: &str) -> Result<TurnId> {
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
        self.commit(EventPayload::UserMessage {
            msg_id: MsgId::from(format!("msg-user-{}", turn_id.as_str())),
            content: vec![ContentPart::Text {
                text: input.to_owned(),
            }],
            steered: false,
        });
        self.commit(EventPayload::TurnStarted {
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
            let after = since
                .unwrap_or_else(|| events.iter().rev().find_map(|event| event.seq).unwrap_or(0));
            // No `since` is a frontend that wants the stream from now on; what
            // came before it is `snapshot`'s to tell it.
            let replay: Vec<StreamItem> = if since.is_some() {
                events
                    .iter()
                    .filter(|event| event.seq.is_some_and(|seq| seq > after))
                    .cloned()
                    .map(|event| StreamItem::Event {
                        event: Box::new(event),
                        queued_at: None,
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

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        let mut events = Self::lock(&self.events);
        // A session nothing has happened to yet still has a log with the event
        // that says what it is.
        self.open_log(&mut events);
        Ok(servo_agent_core::fold(events.clone()))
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
#[derive(Debug, Default)]
pub struct FakeManager {
    sessions: Mutex<Vec<Arc<FakeSession>>>,
    /// Scripts waiting for the sessions this manager will open, in order.
    scripts: Mutex<VecDeque<Vec<FakeTurn>>>,
    models: Vec<String>,
    warnings: Vec<String>,
    /// The message every session it opens fails its wait with, when a test needs
    /// the surface's wait failure rather than a turn's.
    fails_to_wait: Mutex<Option<String>>,
    /// The message every close fails with, when a test needs a log that could not
    /// be finished rather than a run that could not start.
    fails_to_close: Mutex<Option<String>>,
}

impl FakeManager {
    /// A manager that offers no models.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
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
    pub fn warning(mut self, warning: impl Into<String>) -> Self {
        self.warnings.push(warning.into());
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
impl SessionManager for FakeManager {
    async fn create(&self, opts: CreateOpts) -> Result<Opened> {
        let script = self
            .scripts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
            .unwrap_or_default();
        let mut session = FakeSession::with_script(script);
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
        })
    }

    async fn resume(&self, opts: ResumeOpts) -> Result<Opened> {
        let ResumeOpts { target, cwd, model } = opts;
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
                SessionMeta {
                    id: session.id(),
                cwd: session.cwd().display().to_string(),
                title: None,
                created_at: "2026-01-01T00:00:00.000Z".to_owned(),
                updated_at: "2026-01-01T00:00:00.000Z".to_owned(),
                    // The model it asks now, not the one it opened on: a switch
                    // a surface made is what the next turn would use.
                    model: info.model,
                    provider: info.provider,
                    api: info.api,
                    parent_id: None,
                    depth: session.depth(),
                    forked_from: None,
                    status: session.status(),
                    servo_version: "fake".to_owned(),
                }
            })
            .collect();
        Ok(Listing {
            entries,
            warnings: Vec::new(),
        })
    }

    fn models(&self) -> Vec<String> {
        self.models.clone()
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
}

/// The sequence number an item carries, if it is a committed event.
fn sequence(item: &StreamItem) -> Option<u64> {
    match item {
        StreamItem::Event { event, .. } => event.seq,
        StreamItem::Lagged { .. } => None,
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
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_scripted_turn_answers_with_its_id() {
        let session = FakeSession::with_script([FakeTurn::new("hi", "hello")]);
        let sent = session.send("hi").await.unwrap();
        let outcome = session.finish_turn();
        assert_eq!(outcome.turn_id, sent);
        assert_eq!(outcome.text, "hello");
        assert_eq!(session.sent(), ["hi"]);
        assert!(!session.is_busy());
    }

    /// A handle that cannot steer must not claim a delivery it did not make: the
    /// default sends the input as a turn and says it was queued.
    #[tokio::test]
    async fn a_handle_that_cannot_steer_queues_the_input_and_says_so() {
        let session = FakeSession::with_script([FakeTurn::new("use v2", "ok")]);
        let delivery = session.steer("use v2").await.unwrap();
        let outcome = session.finish_turn();
        assert_eq!(delivery, servo_agent_sdk::Delivery::Queued(outcome.turn_id));
        assert_eq!(session.sent(), ["use v2"]);
    }

    #[tokio::test]
    async fn a_turn_starts_when_it_is_sent_and_ends_when_it_is_finished() {
        let session = FakeSession::with_script([FakeTurn::new("hi", "hello")]);
        session.send("hi").await.unwrap();
        session.finish_turn();
        let events: Vec<Event> = FakeSession::lock(&session.events).clone();
        assert_eq!(events.len(), 5);
        assert!(
            matches!(&events[0].payload, EventPayload::SessionCreated { .. }),
            "the log opens with the session it describes"
        );
        let EventPayload::UserMessage { content, .. } = &events[1].payload else {
            panic!("the input is committed before the turn that answers it");
        };
        assert!(matches!(&content[0], ContentPart::Text { text } if text == "hi"));
        assert!(matches!(
            &events[2].payload,
            EventPayload::TurnStarted { .. }
        ));
        let EventPayload::ModelResponse { text, .. } = &events[3].payload else {
            panic!("the reply is committed between the two turn events");
        };
        assert_eq!(text, "hello");
        assert!(matches!(
            &events[4].payload,
            EventPayload::TurnFinished { .. }
        ));
        let folded = servo_agent_core::fold(events);
        assert_eq!(folded.messages.len(), 2);
    }

    #[tokio::test]
    async fn a_subscriber_sees_what_was_committed_before_it_subscribed() {
        let session = FakeSession::new();
        session.commit(EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-9"),
        });
        let mut stream = session.subscribe(Some(0)).await.unwrap();
        let StreamItem::Event { event, .. } = stream.next().await.expect("replayed") else {
            panic!("a replay is an event");
        };
        assert_eq!(event.seq, Some(1));
    }

    #[tokio::test]
    async fn subscribing_without_a_sequence_starts_at_the_live_stream() {
        let session = FakeSession::new();
        session.commit(EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-9"),
        });
        let mut stream = session.subscribe(None).await.unwrap();
        session.commit(EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-10"),
        });
        let StreamItem::Event { event, .. } = stream.next().await.expect("one after subscribing")
        else {
            panic!("a live event is an event");
        };
        assert!(
            matches!(
                &event.payload,
                EventPayload::TurnStarted { turn_id } if turn_id.as_str() == "turn-10"
            ),
            "the earlier event is not replayed"
        );
    }

    #[tokio::test]
    async fn an_event_committed_as_the_stream_is_opened_is_not_lost() {
        let session = Arc::new(FakeSession::new());
        let opening = {
            let session = Arc::clone(&session);
            tokio::spawn(async move { session.subscribe(Some(0)).await })
        };
        session.commit(EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-9"),
        });
        let mut stream = opening.await.unwrap().unwrap();
        session.commit(EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-10"),
        });
        let mut seqs = Vec::new();
        while seqs.len() < 2 {
            match stream.next().await.expect("still subscribed") {
                StreamItem::Event { event, .. } => seqs.extend(event.seq),
                StreamItem::Lagged { .. } => {}
            }
        }
        assert_eq!(seqs, [1, 2]);
    }

    #[tokio::test]
    async fn a_subscriber_that_falls_behind_loses_no_committed_event() {
        let session = FakeSession::new();
        let mut stream = session.subscribe(Some(0)).await.unwrap();
        for turn in 0..100 {
            session.commit(EventPayload::TurnStarted {
                turn_id: TurnId::from(format!("turn-{turn}")),
            });
        }
        let mut seqs = Vec::new();
        while seqs.len() < 100 {
            match stream.next().await.expect("still subscribed") {
                StreamItem::Event { event, .. } => seqs.extend(event.seq),
                StreamItem::Lagged { dropped } => assert!(dropped > 0, "a lag reports a gap"),
            }
        }
        assert_eq!(seqs, (1..=100).collect::<Vec<u64>>(), "every seq, in order");
    }

    #[tokio::test]
    async fn a_subscriber_can_resume_after_the_last_sequence_number_it_saw() {
        let session = FakeSession::new();
        for turn in ["turn-1", "turn-2"] {
            session.commit(EventPayload::TurnStarted {
                turn_id: TurnId::from(turn),
            });
        }
        let mut stream = session.subscribe(Some(1)).await.unwrap();
        let StreamItem::Event { event, .. } = stream.next().await.expect("one after 1") else {
            panic!("a replay is an event");
        };
        assert_eq!(event.seq, Some(2));
    }

    #[tokio::test]
    async fn a_turn_the_script_does_not_answer_fails_the_send() {
        let empty = FakeSession::new();
        let error = empty.ask("hi").await.unwrap_err();
        assert!(
            error.to_string().contains("nothing left in its script"),
            "{error}"
        );

        let planned = FakeSession::with_script([FakeTurn::new("hi", "hello")]);
        let error = planned.ask("bye").await.unwrap_err();
        assert!(error.to_string().contains("its script answers"), "{error}");
        assert!(planned.sent().is_empty(), "a refused send is not a turn");
        assert!(!planned.is_busy());
    }

    #[tokio::test]
    async fn two_sends_are_answered_in_the_order_they_were_made() {
        let session = FakeSession::with_script([
            FakeTurn::new("one", "first"),
            FakeTurn::new("two", "second"),
        ]);
        let first = session.send("one").await.unwrap();
        let second = session.send("two").await.unwrap();
        let ended = session.finish_turn();
        assert_eq!(ended.turn_id, first);
        assert_eq!(ended.text, "first");
        assert!(session.is_busy(), "the second turn is still in flight");
        let ended = session.finish_turn();
        assert_eq!(ended.turn_id, second);
        assert_eq!(ended.text, "second");
        assert!(!session.is_busy());
    }

    #[tokio::test]
    async fn a_snapshot_folds_the_events_the_session_committed() {
        let session = FakeSession::with_script([FakeTurn::new("hi", "hello")]);
        session.send("hi").await.unwrap();
        session.finish_turn();
        let snapshot = session.snapshot().await.unwrap();
        assert_eq!(snapshot.turns.len(), 1);
        assert_eq!(snapshot.turns[0].turn_id.as_str(), "turn-0");
    }

    #[tokio::test]
    async fn interrupting_a_busy_session_ends_its_turn() {
        let session = FakeSession::with_script([FakeTurn::new("hi", "hello")]);
        session.send("hi").await.unwrap();
        session.interrupt().await.unwrap();
        assert_eq!(session.interrupts(), 1);
        assert!(!session.is_busy());
        assert_eq!(
            session.wait_idle().await.unwrap().reason,
            TurnReason::Interrupted
        );
    }

    #[tokio::test]
    async fn a_manager_remembers_what_it_opened() {
        let manager = FakeManager::new().warning("no history file");
        let opened = manager
            .create(CreateOpts::none().with_model("fake/fast"))
            .await
            .unwrap();
        assert_eq!(opened.warnings, ["no history file"]);
        let resumed = manager
            .resume(ResumeOpts::new(ResumeTarget::Latest, "/fake"))
            .await
            .unwrap();
        assert_eq!(resumed.session.id(), opened.session.id());
        assert_eq!(
            manager.list(ListFilter::all()).await.unwrap().entries.len(),
            1
        );
    }

    #[tokio::test]
    async fn an_ask_answers_its_own_turn_and_leaves_the_one_before_it_open() {
        let session = FakeSession::with_script([
            FakeTurn::new("one", "first"),
            FakeTurn::new("two", "second"),
        ]);
        session.send("one").await.unwrap();
        // The answer belongs to the turn this send started, not to the head of a
        // queue that another frontend's turn is still sitting at.
        assert_eq!(session.ask("two").await.unwrap(), "second");
        assert!(session.is_busy(), "the first turn is still in flight");
        assert_eq!(session.finish_turn().text, "first");
        assert!(!session.is_busy());
    }

    #[tokio::test]
    async fn a_waiter_woken_by_one_turn_reads_the_outcome_that_turn_recorded() {
        let session = Arc::new(FakeSession::with_script([
            FakeTurn::new("one", "first"),
            FakeTurn::new("two", "second"),
        ]));
        session.send("one").await.unwrap();
        session.send("two").await.unwrap();
        let waiting = {
            let session = Arc::clone(&session);
            tokio::spawn(async move { session.wait_idle().await })
        };
        // The first turn ending must not hand the waiter the outcome left over
        // from before it, and must wake it even though a turn follows.
        while !waiting.is_finished() {
            session.finish_turn();
            tokio::task::yield_now().await;
            if !session.is_busy() {
                break;
            }
        }
        assert_eq!(waiting.await.unwrap().unwrap().text, "second");
    }

    #[tokio::test]
    async fn a_switch_is_committed_for_a_frontend_that_reads_the_stream() {
        let session = FakeSession::new();
        let info = session.set_model("fake/fast").await.unwrap();
        assert_eq!(info.model, "fast");
        let events: Vec<Event> = FakeSession::lock(&session.events).clone();
        let Some(EventPayload::ModelChanged {
            provider, model, ..
        }) = events.iter().find_map(|event| match &event.payload {
            EventPayload::ModelChanged { .. } => Some(&event.payload),
            _ => None,
        })
        else {
            panic!("a switch is an event");
        };
        assert_eq!((provider.as_str(), model.as_str()), ("fake", "fast"));
    }

    /// Two switches from different threads are two commits, and the log has to
    /// end on the model the session is on: a fold that disagreed with the live
    /// session would have a surface drawing one model and sending to another.
    #[test]
    fn a_switch_beside_another_leaves_the_log_on_the_live_model() {
        let session = FakeSession::new();
        let specs = ["fake/fast", "fake/slow", "fake/wide", "fake/narrow"];
        for _ in 0..256 {
            let start = std::sync::Barrier::new(specs.len());
            std::thread::scope(|scope| {
                for spec in specs {
                    let (session, start) = (&session, &start);
                    scope.spawn(move || {
                        let runtime = tokio::runtime::Builder::new_current_thread()
                            .build()
                            .unwrap();
                        start.wait();
                        runtime.block_on(session.set_model(spec)).unwrap();
                    });
                }
            });
            let committed = FakeSession::lock(&session.events)
                .iter()
                .rev()
                .find_map(|event| match &event.payload {
                    EventPayload::ModelChanged { model, .. } => Some(model.clone()),
                    _ => None,
                });
            assert_eq!(
                committed.as_deref(),
                Some(session.model_info().model.as_str()),
                "the last switch in the log is the model the session is on"
            );
        }
    }

    #[test]
    fn an_ask_whose_turn_another_caller_ended_is_still_answered() {
        let session = FakeSession::new();
        for _ in 0..128 {
            // One turn each, so a turn an interrupt takes first is one no asker
            // is left waiting on.
            session.extend((0..3).map(|_| FakeTurn::new("hi", "hello")));
            let start = std::sync::Barrier::new(6);
            std::thread::scope(|scope| {
                for asking in [true, true, true, false, false, false] {
                    let (session, start) = (&session, &start);
                    scope.spawn(move || {
                        let runtime = tokio::runtime::Builder::new_current_thread()
                            .build()
                            .unwrap();
                        start.wait();
                        if asking {
                            // Interrupted before it ended means an empty answer,
                            // which is the reply a cancelled turn has.
                            let answer = runtime.block_on(session.ask("hi")).unwrap();
                            assert!(answer == "hello" || answer.is_empty());
                        } else {
                            runtime.block_on(session.interrupt()).unwrap();
                        }
                    });
                }
            });
            assert!(!session.is_busy(), "every turn this round sent has ended");
        }
    }

    #[tokio::test]
    async fn a_live_only_subscriber_that_lags_is_not_given_the_history() {
        let session = FakeSession::new();
        for turn in 0..3 {
            session.commit(EventPayload::TurnStarted {
                turn_id: TurnId::from(format!("turn-{turn}")),
            });
        }
        let mut stream = session.subscribe(None).await.unwrap();
        for turn in 3..100 {
            session.commit(EventPayload::TurnStarted {
                turn_id: TurnId::from(format!("turn-{turn}")),
            });
        }
        while let Some(item) = stream.next().await {
            if let StreamItem::Event { event, .. } = &item {
                assert!(event.seq.is_some_and(|seq| seq > 3), "{event:?}");
                if event.seq == Some(99) {
                    break;
                }
            }
        }
    }

    #[tokio::test]
    async fn a_session_nothing_has_happened_to_still_has_a_log() {
        let session = FakeSession::new()
            .at_depth(1)
            .in_dir("/work")
            .on_model("fake/fast");
        let snapshot = session.snapshot().await.unwrap();
        let opened = snapshot.session.expect("the log says what the session is");
        assert_eq!(opened.session_id, session.id());
        assert_eq!(opened.cwd, "/work");
        assert_eq!(opened.model, "fast");
    }

    #[tokio::test]
    async fn a_model_set_before_the_directory_does_not_open_the_log_early() {
        // The builder's order must not decide what the log says: a session asked
        // for a model first still opens on the directory it was given after.
        let session = FakeSession::new().on_model("fake/fast").in_dir("/work");
        let snapshot = session.snapshot().await.unwrap();
        let opened = snapshot.session.expect("the log says what the session is");
        assert_eq!(opened.cwd, "/work");
        assert_eq!(opened.model, "fast");
        assert_eq!(snapshot.messages.len(), 0, "no switch was committed");
    }

    #[tokio::test]
    async fn a_switch_reaches_a_snapshot_through_the_opened_session() {
        let session = FakeSession::new();
        session.set_model("fake/fast").await.unwrap();
        let snapshot = session.snapshot().await.unwrap();
        assert_eq!(
            snapshot.session.expect("a session is open").model,
            "fast",
            "a switch a frontend made is the model the snapshot reads"
        );
        assert_eq!(snapshot.messages.len(), 0);
    }

    #[test]
    fn a_finish_cannot_publish_a_reply_before_the_prompt_it_answers() {
        use std::sync::Barrier;
        use std::sync::atomic::AtomicBool;

        let session = Arc::new(FakeSession::with_script(
            (0..200).map(|n| FakeTurn::new(format!("in-{n}"), format!("out-{n}"))),
        ));
        let barrier = Arc::new(Barrier::new(2));
        let sent_all = Arc::new(AtomicBool::new(false));
        let sender = {
            let session = Arc::clone(&session);
            let barrier = Arc::clone(&barrier);
            let sent_all = Arc::clone(&sent_all);
            std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .build()
                    .expect("a runtime");
                barrier.wait();
                for n in 0..200 {
                    runtime
                        .block_on(session.send(&format!("in-{n}")))
                        .expect("the script answers");
                }
                sent_all.store(true, Ordering::Release);
            })
        };
        let finisher = {
            let session = Arc::clone(&session);
            let barrier = Arc::clone(&barrier);
            let sent_all = Arc::clone(&sent_all);
            std::thread::spawn(move || {
                barrier.wait();
                loop {
                    // Reading the flag first is what makes it final. A queue seen
                    // empty before it is read can be a turn not sent yet; read
                    // after a drain, it settles whether that drain can be the last.
                    let done = sent_all.load(Ordering::Acquire);
                    if session.end(false, None).is_none() && done {
                        break;
                    }
                    std::hint::spin_loop();
                }
            })
        };
        sender.join().expect("the sender ran");
        finisher.join().expect("the finisher ran");
        assert!(
            !session.is_busy(),
            "it stops only once nothing is left to finish, not on a gap between sends"
        );

        let events = FakeSession::lock(&session.events).clone();
        let text = |event: &Event| match &event.payload {
            EventPayload::UserMessage { content, .. } => match &content[0] {
                ContentPart::Text { text } => Some(text.clone()),
                _ => None,
            },
            EventPayload::ModelResponse { text, .. } => Some(text.clone()),
            _ => None,
        };
        for n in 0..200 {
            let prompt = events
                .iter()
                .position(|event| text(event).as_deref() == Some(&format!("in-{n}")))
                .unwrap_or_else(|| panic!("in-{n} is in the log"));
            let reply = events
                .iter()
                .position(|event| text(event).as_deref() == Some(&format!("out-{n}")))
                .unwrap_or_else(|| panic!("out-{n} is in the log"));
            assert!(prompt < reply, "out-{n} follows in-{n}");
        }
    }

    #[tokio::test]
    async fn interrupting_an_idle_session_is_not_an_error() {
        let session = FakeSession::new();
        session.interrupt().await.unwrap();
        assert_eq!(session.interrupts(), 1);
        assert!(!session.is_busy());
    }

    #[test]
    #[should_panic(expected = "finished a turn it was never sent")]
    fn finishing_a_turn_nobody_sent_panics() {
        FakeSession::new().finish_turn();
    }

    #[tokio::test]
    async fn a_lag_over_committed_events_alone_is_not_reported_as_a_loss() {
        let session = FakeSession::new();
        let mut stream = session.subscribe(None).await.unwrap();
        for turn in 0..100 {
            session.commit(EventPayload::TurnStarted {
                turn_id: TurnId::from(format!("turn-{turn}")),
            });
        }
        while let Some(item) = stream.next().await {
            match item {
                StreamItem::Lagged { dropped } => {
                    panic!("the log gives every lost event back, so {dropped} were not lost");
                }
                StreamItem::Event { event, .. } => {
                    if matches!(
                        &event.payload,
                        EventPayload::TurnStarted { turn_id } if turn_id.as_str() == "turn-99"
                    ) {
                        break;
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn a_lag_says_how_much_live_output_is_gone() {
        let session = FakeSession::new();
        let mut stream = session.subscribe(None).await.unwrap();
        for turn in 0..60 {
            session.transient(EventPayload::TurnStarted {
                turn_id: TurnId::from(format!("live-{turn}")),
            });
        }
        for turn in 0..60 {
            session.commit(EventPayload::TurnStarted {
                turn_id: TurnId::from(format!("turn-{turn}")),
            });
        }
        // The output is counted as it falls out of the channel, not in one go: a
        // transient still buffered is one this reader can still read, so a notice
        // that named it would be reporting a loss that has not happened.
        let mut dropped = 0;
        let mut read = 0;
        // Every transient ends up on one side or the other: the channel dropped it,
        // or it is still in the channel for this reader to be handed.
        while dropped + read < 60 {
            match stream.next().await.expect("still subscribed") {
                StreamItem::Lagged { dropped: lost } => dropped += lost,
                StreamItem::Event { event, .. } => {
                    if matches!(
                        &event.payload,
                        EventPayload::TurnStarted { turn_id } if turn_id.as_str().starts_with("live-")
                    ) {
                        read += 1;
                    }
                }
            }
        }
        assert!(
            dropped > 0,
            "the channel dropped output the log cannot give"
        );
        assert!(read > 0, "the output it did not drop is read, not reported");
    }

    #[tokio::test]
    async fn a_lag_does_not_count_the_output_the_reader_can_still_read() {
        let session = FakeSession::new();
        let mut stream = session.subscribe(None).await.unwrap();
        for turn in 0..100 {
            session.transient(EventPayload::TurnStarted {
                turn_id: TurnId::from(format!("live-{turn}")),
            });
        }
        let StreamItem::Lagged { dropped } = stream.next().await.expect("still subscribed") else {
            panic!("the first read is the notice of what the channel dropped");
        };
        assert_eq!(dropped, 36, "the 64 the channel still holds are not lost");
        let mut read = Vec::new();
        while let Some(item) = stream.next().await {
            let StreamItem::Event { event, .. } = item else {
                panic!("nothing else was sent, so nothing else can be dropped");
            };
            let EventPayload::TurnStarted { turn_id } = &event.payload else {
                panic!("a transient carries the payload it was sent with");
            };
            read.push(turn_id.to_string());
            if read.len() == 64 {
                break;
            }
        }
        assert_eq!(
            read.first().map(String::as_str),
            Some("live-36"),
            "what survived starts where the dropped ones end"
        );
        assert_eq!(read.last().map(String::as_str), Some("live-99"));
    }

    #[tokio::test]
    async fn two_readers_that_lag_are_each_told_what_their_own_gap_dropped() {
        let session = FakeSession::new();
        let mut first = session.subscribe(None).await.unwrap();
        let mut second = session.subscribe(None).await.unwrap();
        for turn in 0..100 {
            session.transient(EventPayload::TurnStarted {
                turn_id: TurnId::from(format!("live-{turn}")),
            });
        }
        // Reading one reader's gap is not the other's: each is behind by the 36
        // the channel could not hold, and neither loses the count to the other.
        let StreamItem::Lagged { dropped: one } = first.next().await.expect("still subscribed")
        else {
            panic!("the first reader fell behind the channel");
        };
        let StreamItem::Lagged { dropped: two } = second.next().await.expect("still subscribed")
        else {
            panic!("the second reader fell behind the channel");
        };
        assert_eq!((one, two), (36, 36), "each reader lost the same 36");
        for (reader, name) in [(&mut first, "first"), (&mut second, "second")] {
            let Some(StreamItem::Event { event, .. }) = reader.next().await else {
                panic!("{name} is handed what survived the channel");
            };
            let EventPayload::TurnStarted { turn_id } = &event.payload else {
                panic!("a transient carries the payload it was sent with");
            };
            assert_eq!(
                turn_id.as_str(),
                "live-36",
                "{name} starts where the gap ends"
            );
        }
    }

    #[tokio::test]
    async fn a_gap_is_given_back_only_up_to_where_the_reader_was() {
        let session = FakeSession::new();
        let mut stream = session.subscribe(None).await.unwrap();
        for turn in 0..100 {
            session.transient(EventPayload::TurnStarted {
                turn_id: TurnId::from(format!("delta-{turn}")),
            });
        }
        // Committed after the output that the channel still holds: a reader whose
        // gap is filled must not be handed this before the suriving output it was
        // sent after.
        session.commit(EventPayload::Warning {
            code: "done".to_owned(),
            message: "done".to_owned(),
        });
        let mut deltas = Vec::new();
        while let Some(item) = stream.next().await {
            match item {
                StreamItem::Event { event, .. } => match &event.payload {
                    EventPayload::TurnStarted { turn_id } => deltas.push(turn_id.to_string()),
                    EventPayload::Warning { .. } => break,
                    _ => {}
                },
                StreamItem::Lagged { .. } => {}
            }
        }
        assert!(
            !deltas.is_empty(),
            "the output the channel still held is read before what was committed after it"
        );
        assert_eq!(
            deltas.last().map(String::as_str),
            Some("delta-99"),
            "the output that survived the channel ends where it was sent"
        );
    }

    #[tokio::test]
    async fn asking_for_the_model_in_use_commits_nothing() {
        let session = FakeSession::new();
        session.set_model("fake/fast").await.unwrap();
        let before = FakeSession::lock(&session.events).len();
        let info = session.set_model("fake/fast").await.unwrap();
        assert_eq!(info.model, "fast");
        assert_eq!(
            FakeSession::lock(&session.events).len(),
            before,
            "a switch to the model in use is not a change to record"
        );
    }

    #[tokio::test]
    async fn a_listing_reports_the_model_and_the_state_the_session_is_in() {
        let manager = FakeManager::new().scripting([[FakeTurn::new("hi", "hello")]]);
        manager
            .create(CreateOpts::none().with_cwd("/one"))
            .await
            .unwrap();
        let session = manager.opened().remove(0);
        session.set_model("fake/fast").await.unwrap();
        session.send("hi").await.unwrap();
        let listed = manager.list(ListFilter::default()).await.unwrap().entries;
        assert_eq!(listed[0].model, "fast");
        assert_eq!(listed[0].status, SessionStatus::Active);
        session.finish_turn();
        let listed = manager.list(ListFilter::default()).await.unwrap().entries;
        assert_eq!(listed[0].status, SessionStatus::Idle);
    }

    #[tokio::test]
    async fn a_subscriber_that_joined_before_the_log_opened_is_still_told_what_session_it_is() {
        let session = FakeSession::with_script([FakeTurn::new("hi", "hello")]);
        // Nothing has happened to it, so the log the session event opens with does
        // not exist yet and no replay can carry it.
        let mut stream = session.subscribe(Some(0)).await.unwrap();
        session.send("hi").await.unwrap();
        let StreamItem::Event { event, .. } = stream.next().await.expect("still subscribed") else {
            panic!("nothing was dropped, so the first item is the event");
        };
        assert!(
            matches!(&event.payload, EventPayload::SessionCreated { .. }),
            "the stream says what session it is before it says what the turn did"
        );
    }

    #[test]
    fn a_send_holds_the_close_until_the_turn_it_admits_is_published() {
        use std::sync::atomic::AtomicBool;

        let session = Arc::new(FakeSession::with_script([FakeTurn::new("hi", "hello")]));
        // Holding the queue parks the send where a close can be lost: it has read
        // the reason and has not published the turn yet.
        let open = FakeSession::lock(&session.open);
        let sending = {
            let session = Arc::clone(&session);
            std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("a runtime");
                runtime.block_on(session.send("hi")).map(|_| ())
            })
        };
        // The input in the log is the send past its admission, parked on the queue
        // with the reason it read still in hand.
        while session.sent().is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let published = Arc::new(AtomicBool::new(false));
        let closing = {
            let session = Arc::clone(&session);
            let published = Arc::clone(&published);
            std::thread::spawn(move || {
                *FakeSession::lock(&session.closed) = Some(EndReason::Completed);
                published.store(true, Ordering::Release);
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            !published.load(Ordering::Acquire),
            "a close that overtook the send would settle a queue the turn was not in"
        );
        drop(open);
        sending
            .join()
            .expect("the sender ran")
            .expect("the script answers");
        closing.join().expect("the closer ran");
        assert!(
            published.load(Ordering::Acquire),
            "the close goes ahead once the send has published its turn"
        );
    }

    #[tokio::test]
    async fn a_closed_session_takes_no_more_turns_and_is_not_resumed() {
        let manager = FakeManager::new().scripting([[FakeTurn::new("hi", "hello")]]);
        let opened = manager
            .create(CreateOpts::none().with_cwd("/one"))
            .await
            .unwrap();
        let session = manager.opened().remove(0);
        session.send("hi").await.unwrap();
        manager
            .close(Arc::clone(&opened.session), EndReason::Completed)
            .await
            .unwrap();
        let settled = session
            .wait_idle()
            .await
            .expect("closing settles the turn the session had in flight");
        assert_eq!(settled.reason, TurnReason::Interrupted);
        assert!(session.send("again").await.is_err());
        assert!(session.set_model("fake/fast").await.is_err());
        assert!(
            manager
                .resume(ResumeOpts::new(ResumeTarget::Latest, "/one"))
                .await
                .is_err(),
            "a closed session is not one to hand back"
        );
    }

    #[tokio::test]
    async fn a_manager_opens_the_sessions_it_was_scripted_with() {
        let manager = FakeManager::new().scripting([[FakeTurn::new("hi", "hello")]]);
        let opened = manager.create(CreateOpts::none()).await.unwrap();
        let answer = opened.session.ask("hi").await.unwrap();
        assert_eq!(answer, "hello");
    }

    #[tokio::test]
    async fn a_manager_lists_and_resumes_the_sessions_of_one_directory() {
        let manager = FakeManager::new();
        let first = manager
            .create(CreateOpts::none().with_cwd("/one"))
            .await
            .unwrap();
        let second = manager
            .create(CreateOpts::none().with_cwd("/two"))
            .await
            .unwrap();
        let listed = manager
            .list(ListFilter::in_dir("/one").with_limit(1))
            .await
            .unwrap()
            .entries;
        assert_eq!(listed.len(), 1, "the limit is per directory");
        assert_eq!(listed[0].id, first.session.id());
        assert_eq!(listed[0].cwd, "/one");
        let resumed = manager
            .resume(ResumeOpts::new(ResumeTarget::Latest, "/one"))
            .await
            .unwrap();
        assert_eq!(resumed.session.id(), first.session.id());
        let resumed = manager
            .resume(ResumeOpts::new(ResumeTarget::Latest, "/two"))
            .await
            .unwrap();
        assert_eq!(resumed.session.id(), second.session.id());
    }

    #[tokio::test]
    async fn a_prefix_that_names_two_sessions_resumes_neither() {
        let manager = FakeManager::new();
        let first = manager.create(CreateOpts::none()).await.unwrap();
        manager.create(CreateOpts::none()).await.unwrap();
        let resumed = manager
            .resume(ResumeOpts::new(ResumeTarget::Id("01J".to_owned()), "/fake"))
            .await;
        assert!(resumed.is_err(), "an ambiguous prefix is refused");
        let resumed = manager
            .resume(ResumeOpts::new(
                ResumeTarget::Id(first.session.id().as_str().to_owned()),
                "/fake",
            ))
            .await
            .unwrap();
        assert_eq!(resumed.session.id(), first.session.id());
    }

    #[tokio::test]
    async fn a_session_that_was_already_opened_takes_a_script_later() {
        let session = FakeSession::new();
        session.extend([FakeTurn::new("hi", "hello")]);
        assert_eq!(session.ask("hi").await.unwrap(), "hello");
    }

    #[tokio::test]
    async fn a_fake_session_refuses_questions_until_it_is_given_outcomes() {
        let session = FakeSession::new();
        let question = QuestionId::from("q_1");
        let error = session
            .resolve_question(&question, QuestionReply::Declined)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("cannot resolve question q_1"));
        assert_eq!(
            session.resolved_questions(),
            [(question, QuestionReply::Declined)]
        );
    }

    #[tokio::test]
    async fn a_question_capable_fake_session_hands_out_scripted_outcomes_in_order() {
        let first = QuestionId::from("q_1");
        let second = QuestionId::from("q_2");
        let third = QuestionId::from("q_3");
        let session = FakeSession::new().answering_questions([
            Ok(()),
            Ok(()),
            Err(Error::Other("the surface closed".to_owned())),
        ]);
        session
            .resolve_question(&first, QuestionReply::Answered("a red one".to_owned()))
            .await
            .unwrap();
        session
            .resolve_question(&second, QuestionReply::Declined)
            .await
            .unwrap();
        let error = session
            .resolve_question(&third, QuestionReply::Declined)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("the surface closed"));
        let exhausted = session
            .resolve_question(&QuestionId::from("q_4"), QuestionReply::Declined)
            .await
            .unwrap_err();
        assert!(exhausted.to_string().contains("no question outcome left"));
        assert_eq!(
            session.resolved_questions(),
            [
                (first, QuestionReply::Answered("a red one".to_owned())),
                (second, QuestionReply::Declined),
                (third, QuestionReply::Declined),
                (QuestionId::from("q_4"), QuestionReply::Declined),
            ]
        );
    }
}
