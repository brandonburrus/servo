//! A session that runs in its host, held as any other session is.
//!
//! A surface is written against the SDK's session traits, and [`RemoteSession`]
//! implements them over a [`Client`]. One task takes everything the host says, in the
//! order it was said: the events go to a [`Fanout`] of this process, which answers whoever
//! reads them, and the rest is what the traits' questions that do not wait are answered
//! from. A call returns once what the host said before its answer has been taken, so a
//! surface finds what it asked for as soon as it is told that it has it.

use super::Lane;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, PoisonError, Weak};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures::future::BoxFuture;
use servo_agent_plugin_sdk::protocol::connection::PressWidget;
use servo_agent_plugin_sdk::protocol::connection::{
    Answer, Apply, Attach, AttachmentId, BlobPart, Call, CheckGlob, CheckPermissions, ClientKind,
    Complete, Data, DeliveryKind, DropQueued, HandoffDraft, HandoffTo, History, Interrupt, Leave,
    MessageBody, Moved, Open, OutputPart, Phase, Place, Present, ReadBlob, ReadChangeViews,
    ReadChangedContent, ReadChanges, ReadCommandChanges, ReadContextUse, ReadData, ReadFileChanges,
    ReadModels, ReadOutput, ReadSpending, ReadSpendingTotals, Reload, RetryTurn, RunShell,
    SendInput, SendUnsent, Set, SetBudget, Settled, State, SteerInput, Stop, StopHandoff,
    TakeQueued, WriteHandoff,
};
use servo_agent_plugin_sdk::protocol::{AssistantBlock, ShownWidget, WidgetAnswer};
use servo_agent_plugin_sdk::{
    Activity, AgentInfo, AgentLoad, ApprovalDecision, ApprovalId, ApprovalReport, Attachment,
    BackgroundProcesses, BlobRef, CallId, ChangeSet, ChangeSide, ChangeView, ChildHandle,
    ChildSpec, CommittedPayload, Completions, ConfigApplied, ContextUse, Delivery, Error, Event,
    EventPayload, EventStream, FileDiff, ForkTake, GlobCheck, GrantDecision, GrantId, HistoryPage,
    Input, ModelInfo, ModelOffers, PermissionAnswer, PermissionCheck, PermissionId, PermissionMode,
    PermissionPattern, PermissionReport, PromptAdornment, PromptReport, QuestionId, QuestionReply,
    QueueId, ReadWorkflowRun, ReasoningInfo, ReloadReport, Result, SandboxPosture, SessionDriver,
    SessionId, SessionOps, SessionRef, SessionSnapshot, SlashCommandEntry, Spawned, SpendingReport,
    SpendingTotals, Standing, StatusContribution, StopWorkflow, StoredSession, StreamItem,
    SwitchTo, Switched, TransientPayload, TurnId, TurnOutcome, TurnReason, WarnParams, WatchFrom,
    Watched, WorkflowLook,
};
use tokio::sync::{Mutex, OwnedMutexGuard, watch};
use tokio::task::JoinHandle;

use super::client::{Answering, Called, Client, Connected, FromHost, HostSaid, lane_of, lost};
use super::server::STAGED_MOST;
use crate::clock::now_ms;
use crate::events::Fanout;

mod agents;
mod files;
mod interrupt;
mod jobs;
mod log;
mod prompt;
mod slash;

use agents::{Agent, Agents, Told};
use files::{Kept, Uploaded};
use interrupt::Given;
use log::Log;
use prompt::Drawn;
use slash::Slash;

/// A session in another process.
///
/// Dropping it closes the connection, which the host takes for a surface that was lost,
/// and the session goes on. [`leave`](Self::leave) goes on purpose, and
/// [`stop`](Self::stop) ends the session.
pub struct RemoteSession {
    /// For what this hands out, which must not keep the connection open.
    me: Weak<Self>,
    id: SessionId,
    client: Client,
    log: Arc<Log>,
    agents: Arc<Agents>,
    slash: Arc<Slash>,
    drawn: Drawn,
    seen: Arc<watch::Sender<Seen>>,
    /// Where the next message was typed, if not in this session.
    typed_in: std::sync::Mutex<Option<SessionId>>,
    /// Held by each message until it is on its way to the host. Its files go first, and the
    /// next message must not overtake it meanwhile.
    turnstile: Arc<Mutex<()>>,
    kept: Arc<Kept>,
    following: JoinHandle<()>,
}

/// A session that is being joined. Dropping this takes leave of it: a connection that only
/// ends is a terminal that was lost, for which a session may have to end.
struct Unshown(Option<Client>);

impl Unshown {
    fn shows(mut self) {
        self.0 = None;
    }
}

impl Drop for Unshown {
    fn drop(&mut self) {
        if let Some(client) = self.0.take() {
            // Written before the connection closes.
            let _ = client.begin(Leave::default(), Lane::Ordered);
        }
    }
}

/// What a wait for a session to be [finished](Standing::finished) came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Waited {
    /// It is finished, and this is its last turn, unless none has run in this host.
    Finished(Option<TurnId>),
    /// The session was ended before that.
    Ended,
    /// This session took its place before that, and is the one to wait for.
    Moved(SessionId),
    /// The connection ended without a word of the session, as when its host crashed.
    Lost,
}

/// What the host has said besides the events, as far as it was taken.
#[derive(Debug, Default)]
struct Seen {
    state: State,
    /// The newest turn that the events tell of. They come at once and `state` a moment
    /// later, so until that says how this turn ended, it is one that runs.
    turn: Option<TurnId>,
    /// How the last turn ended, with what it said.
    last: Option<Arc<TurnOutcome>>,
    /// How many times the host told of its slash commands, which it does when they change.
    commands: u64,
    /// How many things the host said have been taken, the events with them.
    taken: u64,
    /// How many messages are on their way.
    sending: u32,
    /// The messages the host was given and has not answered.
    given: Vec<Arc<Given>>,
    /// Whether the host took a message and has told of no turn since. That message is in
    /// the turn it starts next.
    starting: bool,
    /// Whether the connection has ended, and everything that came over it was taken.
    over: bool,
    life: Life,
    /// Whether the session goes on, once this surface has let go of it. How the connection
    /// ends says nothing about that then.
    let_go: Option<bool>,
}

/// What has become of the session, as far as the host said.
#[derive(Debug, Default)]
enum Life {
    #[default]
    Goes,
    /// Another session took its place. How this one ends is not said any more.
    Moved(SessionId),
    /// The session ended, with what was wrong with that.
    Ended(Option<String>),
    /// The connection ended without a word of the session.
    Lost,
}

impl Life {
    /// Another session, `to`, took its place.
    fn moves(&mut self, to: SessionId) {
        *self = Self::Moved(to);
    }

    /// The host says that it ended. One that moved goes on as the other.
    fn ends(&mut self, badly: Option<String>) {
        if !matches!(self, Self::Moved(_)) {
            *self = Self::Ended(badly);
        }
    }

    /// Nothing more comes over the connection.
    fn is_cut_off(&mut self) {
        if matches!(self, Self::Goes) {
            *self = Self::Lost;
        }
    }
}

impl Seen {
    fn is_working(&self) -> bool {
        let activity = self.state.activity.as_ref();
        activity.is_some_and(|activity| activity.phase == Phase::Working)
    }

    /// Whether the host said that the session ended.
    fn has_ended(&self) -> bool {
        matches!(self.life, Life::Ended(_))
    }

    fn moved(&self) -> Option<&SessionId> {
        match &self.life {
            Life::Moved(to) => Some(to),
            _ => None,
        }
    }

    /// Whether the session is over for whoever holds it here. One that moved goes on
    /// elsewhere, unless it was let go of for good.
    fn is_over(&self) -> bool {
        match (self.let_go, &self.life) {
            (Some(false), _) | (_, Life::Ended(_)) => true,
            (_, Life::Moved(_)) | (Some(true), _) => false,
            (None, Life::Lost) => true,
            (None, Life::Goes) => false,
        }
    }

    fn busy(&self) -> bool {
        let last = self.last.as_ref().map(|last| &last.turn_id);
        self.sending > 0
            || self.is_working()
            || self.turn.as_ref().is_some_and(|turn| last != Some(turn))
    }

    /// Take over what `change` says, once the events before it are in `fanout`.
    fn merge(&mut self, change: State, fanout: &Fanout) {
        let turn = change
            .activity
            .as_ref()
            .and_then(|told| told.last_turn.as_ref());
        if let Some(turn) = turn
            && self
                .last
                .as_ref()
                .is_none_or(|last| last.turn_id != turn.turn_id)
        {
            let text = reply_of(fanout, &turn.turn_id).unwrap_or_default();
            // The host tells the events before the state they led to, so there are none of
            // this turn, and there will be none of any other: its log has failed. The last
            // turn they told of is over too.
            if !told_end_of(fanout, &turn.turn_id) {
                self.turn = None;
            }
            let outcome = TurnOutcome::new(turn.turn_id.clone(), turn.reason, text);
            self.last = Some(Arc::new(match &turn.stopped_by {
                Some(plugin) => outcome.with_stopped_by(plugin.clone()),
                None => outcome,
            }));
        }
        self.commands += u64::from(change.commands.is_some());
        self.state.merge(change);
        self.starting &= self.is_working();
    }
}

impl fmt::Debug for RemoteSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteSession")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Drop for RemoteSession {
    fn drop(&mut self) {
        // It holds the connection open for as long as it runs.
        self.following.abort();
        self.slash.let_go();
        self.log.fanout.release();
        self.agents.end();
        self.slash.end();
    }
}

/// One message, which counts as work of the session until this is dropped.
struct Message<'a> {
    session: &'a RemoteSession,
    /// Where it was typed, if not in the session, until the host has it.
    typed_in: Option<SessionId>,
}

impl Message<'_> {
    /// Call the host with it, and let the next one go once this one is on its way.
    /// `turn` says which turn an answer names.
    ///
    /// The host keeps them in order from there, and can take minutes to answer while it
    /// waits for the provider's key. An interrupt has to find all of them there.
    async fn hand_over<C: Call>(
        mut self,
        first: OwnedMutexGuard<()>,
        message: C,
        turn: impl Fn(&C::Reply) -> &TurnId,
    ) -> Result<C::Reply> {
        if self.typed_in.is_some() {
            let from = Place::default().with_from(self.typed_in.clone());
            self.session.call(from).await?;
        }
        let session = self.session;
        let called = session.client.begin(message, lane_of::<C>())?;
        let mut given = interrupt::Giving::of(&session.seen, called.pushed.number);
        drop(first);
        let reply = session.answered(called).await?;
        given.taken_in(turn(&reply));
        self.typed_in = None;
        Ok(reply)
    }
}

impl Drop for Message<'_> {
    fn drop(&mut self) {
        self.session.seen.send_modify(|seen| seen.sending -= 1);
        // It was not taken, so it is still with the person.
        if let Some(typed_in) = self.typed_in.take() {
            self.session.typed_in().get_or_insert(typed_in);
        }
    }
}

impl RemoteSession {
    /// Join the session behind `connected`, on the current runtime.
    pub async fn join(connected: Connected) -> Result<Arc<Self>> {
        let (client, welcome, mut from_host) = match connected {
            Connected::Ready {
                client,
                welcome,
                from_host,
            } => (client, welcome, from_host),
            Connected::Incompatible { welcome, .. } => {
                return Err(Error::Other(format!(
                    "session {} runs in Servo {}, which this Servo cannot connect to",
                    welcome.session_id, welcome.version
                )));
            }
        };
        // Whoever gives up from here on never showed the session.
        let unshown = Unshown(Some(client.clone()));
        let (place, moment) = client.call_in_place(Open::default()).await?;
        let log = Arc::new(Log::joined(moment));
        let mut seen = Seen::default();
        // The events start after the answer, so what came before it is only what
        // surrounds the conversation.
        while seen.taken < place {
            match from_host.next().await {
                Some(HostSaid::State(change)) => seen.merge(*change, &log.fanout),
                Some(HostSaid::Moved(to, answering)) => goes(&mut seen, &to, answering),
                Some(_) => {}
                None => return Err(lost()),
            }
            seen.taken += 1;
        }
        if seen.moved().is_some() {
            log.fanout.release();
        }
        unshown.shows();
        let seen = Arc::new(watch::Sender::new(seen));
        let agents = Arc::<Agents>::default();
        let slash = Arc::<Slash>::default();
        let kept = Arc::<Kept>::default();
        let following = tokio::spawn(follow(
            from_host,
            client.clone(),
            (Arc::clone(&log), Arc::clone(&kept)),
            Arc::clone(&agents),
            Arc::clone(&slash),
            Arc::clone(&seen),
        ));
        Ok(Arc::new_cyclic(|me| Self {
            me: Weak::clone(me),
            id: welcome.session_id,
            client,
            log,
            agents,
            slash,
            drawn: Drawn::default(),
            seen,
            typed_in: std::sync::Mutex::default(),
            turnstile: Arc::default(),
            kept,
            following,
        }))
    }

    /// Settle where the session goes on, right before the first message to it. If it moved,
    /// the answer is the same whenever it is asked for. One that has ended stays where it
    /// is, and one whose host is lost is an error.
    pub async fn place(&self) -> Result<Settled> {
        let settled = match self.call(Place::default()).await {
            Ok(settled) => settled,
            // Its host is gone, or about to be.
            Err(error) => {
                let seen = self.seen.borrow();
                match &seen.life {
                    Life::Moved(to) => Settled::default().with_moved(Some(Moved::new(to.clone()))),
                    Life::Ended(_) => Settled::default(),
                    Life::Goes | Life::Lost => return Err(error),
                }
            }
        };
        if let Some(moved) = &settled.moved {
            let moved = moved.session_id.clone();
            self.seen.send_modify(|seen| seen.life.moves(moved));
        }
        Ok(settled)
    }

    /// Whether another session took the place of this one. This one is not over then: it
    /// goes on as the other, which [`place`](Self::place) names.
    #[must_use]
    pub fn is_moved(&self) -> bool {
        self.seen.borrow().moved().is_some()
    }

    /// The next message was typed in `session`, whose place this one took, so what it names
    /// is read there. That is over once the person is offered the files of this one, or runs
    /// a command in it: they are typing here then.
    pub fn was_typed_in(&self, session: SessionId) {
        *self.typed_in() = Some(session);
    }

    fn typed_in(&self) -> std::sync::MutexGuard<'_, Option<SessionId>> {
        self.typed_in.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// End the session and its host, and wait until both are over. One that has ended
    /// already is no error.
    pub async fn stop(&self) -> Result<()> {
        self.slash.leaves();
        let stopped = self.client.call(Stop::default()).await;
        if stopped.is_err() && !self.client.is_lost() {
            return stopped.map(drop);
        }
        if self.ends().await {
            return self.ended_well();
        }
        stopped.map(drop)
    }

    /// Leave, and end the session unless another surface has it, which the host decides in
    /// one look at who is there. Whether it goes on. One that ends is waited for, as by
    /// [`stop`](Self::stop).
    pub async fn leave_ending(&self) -> Result<bool> {
        self.slash.leaves();
        let leave = Leave::default().with_end(true);
        // Past a file that is still going out, as `stop` goes.
        let left = match self.client.begin(leave, Lane::PastLong) {
            Ok(called) => self.answered(called).await,
            Err(error) => Err(error),
        };
        match left {
            Ok(left) if left.goes_on => {
                self.lets_go(true);
                Ok(true)
            }
            Err(error) if !self.client.is_lost() => Err(error),
            left => match self.ends().await {
                true => self.ended_well().map(|()| false),
                false => left.map(|left| left.goes_on),
            },
        }
    }

    /// Let go of the session, which goes on. Leaving one whose connection has ended is no
    /// error, unless the host said that something was wrong with how the session ended.
    pub async fn leave(&self) -> Result<()> {
        if self.client.is_lost() {
            return self.ended_well();
        }
        self.slash.leaves();
        let left = self.client.call(Leave::default()).await;
        if left.is_err() && self.client.is_lost() {
            return self.ended_well();
        }
        left?;
        self.lets_go(true);
        Ok(())
    }

    fn ended_well(&self) -> Result<()> {
        match &self.seen.borrow().life {
            Life::Ended(Some(wrong)) => Err(Error::Other(wrong.clone())),
            _ => Ok(()),
        }
    }

    /// This surface lets go of the session, which `goes_on` or not. The first word counts.
    fn lets_go(&self, goes_on: bool) {
        self.seen.send_modify(|seen| {
            seen.let_go.get_or_insert(goes_on);
        });
    }

    /// Let go of the session without a word, as a terminal that is lost does. `goes_on` is
    /// what comes of that, since the host will not say: from here on the session has ended
    /// unless it does. One whose host was lost before has ended all the same.
    pub fn hang_up(&self, goes_on: bool) {
        self.lets_go(goes_on && !self.client.is_lost());
        self.slash.leaves();
        self.client.hang_up();
    }

    /// Whether this surface has let go of the session, by leaving it or by hanging up.
    #[must_use]
    pub fn was_let_go(&self) -> bool {
        self.seen.borrow().let_go.is_some()
    }

    /// The slash commands of the session's plugins. Each runs in the host, and does what it
    /// does to a surface through the services it is given here.
    ///
    /// They are the same objects for as long as the host has the same commands. There are
    /// none until it has told of them, which it does within moments of being joined.
    #[must_use]
    pub fn slash_commands(&self) -> Vec<Arc<SlashCommandEntry>> {
        let seen = self.seen.borrow();
        let commands = seen.state.commands.as_deref();
        self.slash.commands(&self.me, seen.commands, commands)
    }

    /// What the session's plugins draw around the prompt now. They are the same objects
    /// while only what they draw changes.
    #[must_use]
    pub fn prompt_adornments(&self) -> Vec<Arc<dyn PromptAdornment>> {
        let seen = self.seen.borrow();
        let prompt = seen.state.prompt.as_ref();
        let told = prompt.map_or(&[][..], |prompt| &prompt.adornments);
        self.drawn.adornments(&self.me, told)
    }

    /// What the session's plugins have to report, which the host has chosen one of.
    #[must_use]
    pub fn statuses(&self) -> Vec<Arc<dyn StatusContribution>> {
        vec![self.drawn.status(&self.me)]
    }

    /// Wait until the session is finished, or until it cannot be any more.
    pub async fn until_finished(&self) -> Waited {
        let mut seen = self.seen.subscribe();
        let seen =
            seen.wait_for(|seen| seen.over || seen.moved().is_some() || self.stands(seen).finished);
        let Ok(seen) = seen.await else {
            return Waited::Lost;
        };
        match &seen.life {
            Life::Moved(to) => Waited::Moved(to.clone()),
            Life::Goes | Life::Ended(_) if !seen.over => {
                Waited::Finished(seen.last.as_ref().map(|last| last.turn_id.clone()))
            }
            Life::Ended(_) => Waited::Ended,
            Life::Goes | Life::Lost => Waited::Lost,
        }
    }

    /// How the session stands by what was `seen` of it.
    fn stands(&self, seen: &Seen) -> Standing {
        let activity = seen.state.activity.as_ref();
        let ended = seen.has_ended();
        match activity.and_then(|activity| activity.standing) {
            Some(told) if ended || !(seen.over || seen.busy()) => told,
            // The events, and a message on its way, are ahead of what was told.
            Some(told) if !seen.over => {
                Standing::default().with_used(told.used || self.log.fanout.used())
            }
            // What a host said that is lost holds for nothing.
            _ => Standing::default(),
        }
    }

    /// Wait for the connection to end, and say whether the session had ended by then.
    async fn ends(&self) -> bool {
        let mut seen = self.seen.subscribe();
        let seen = seen.wait_for(|seen| seen.over).await;
        seen.is_ok_and(|seen| seen.has_ended())
    }

    /// Call the host, and return once what it said before its answer has been taken.
    async fn call<C: Call>(&self, call: C) -> Result<C::Reply> {
        self.answered(self.client.begin(call, lane_of::<C>())?)
            .await
    }

    async fn answered<C: Call>(&self, called: Called<C>) -> Result<C::Reply> {
        let (place, reply) = called.answered().await?;
        let mut seen = self.seen.subscribe();
        let _ = seen.wait_for(|seen| seen.over || seen.taken >= place).await;
        Ok(reply)
    }

    /// Read something of what the host said last.
    fn told<T>(&self, read: impl FnOnce(&State) -> Option<T>) -> Option<T> {
        read(&self.seen.borrow().state)
    }

    fn message(&self) -> Message<'_> {
        self.seen.send_modify(|seen| seen.sending += 1);
        // At once: what the person does after this is not about this message.
        let typed_in = self.typed_in().take();
        Message {
            session: self,
            typed_in,
        }
    }

    /// Give the host the files of a message, or none of them when it would refuse one: it
    /// keeps what it has until a message names it.
    async fn upload(&self, files: &[Attachment]) -> Result<(Vec<AttachmentId>, Vec<String>)> {
        for file in files {
            file.kind()
                .map_err(|error| Error::Invalid(error.to_string()))?;
        }
        if files.iter().map(|file| file.bytes().len()).sum::<usize>() > STAGED_MOST {
            return Err(Error::Invalid(format!(
                "the files of one message may have {} MiB in all: send some of them with another",
                STAGED_MOST / (1024 * 1024)
            )));
        }
        let mut uploaded = Uploaded::to(&self.client);
        let mut hashes = Vec::with_capacity(files.len());
        for file in files {
            let attach = Attach::new(file.name(), STANDARD.encode(file.bytes()));
            let staged = self.client.call(attach).await?;
            uploaded.add(staged.attachment_id);
            hashes.push(staged.sha256);
        }
        Ok((uploaded.named(), hashes))
    }

    /// Keep the files of a message the host took, for as long as it waits there.
    fn keep(&self, files: Vec<Attachment>, hashes: Vec<String>) {
        let files = hashes.into_iter().zip(files);
        // A host of an older version does not say them.
        let files = files.filter(|(hash, _)| !hash.is_empty());
        self.kept.add(files.collect(), &self.log.fanout);
    }

    /// Why nothing more comes of this session.
    fn gone(&self, seen: &Seen) -> Error {
        match &seen.life {
            Life::Moved(to) => Error::Other(format!("{} goes on as session {to}", self.id)),
            Life::Ended(_) => Error::Other(format!("{} is no longer running", self.id)),
            Life::Goes | Life::Lost => self.client.lost(),
        }
    }

    /// Have `log` write down what the host told and this surface could not read, by its
    /// method.
    pub fn on_unread(&self, log: impl Fn(&str) + Send + 'static) {
        self.client.on_unread(log);
    }
}

/// Take everything the host says, until the connection ends.
async fn follow(
    mut from_host: FromHost,
    client: Client,
    (log, kept): (Arc<Log>, Arc<Kept>),
    agents: Arc<Agents>,
    slash: Arc<Slash>,
    seen: Arc<watch::Sender<Seen>>,
) {
    let fanout = &log.fanout;
    let mut warned_last = None;
    while let Some(said) = from_host.next().await {
        let at = seen.borrow().taken;
        let (mut change, mut turn) = (None, None);
        let warned_before = warned_last.take();
        match slash.take(&client, said) {
            Some(HostSaid::Event(StreamItem::Event { event, .. })) => {
                if let EventPayload::TurnStarted { turn_id, .. }
                | EventPayload::TurnFinished { turn_id, .. } = &event.payload
                {
                    turn = Some(turn_id.clone());
                }
                let requeued = matches!(
                    &event.payload,
                    EventPayload::Transient(TransientPayload::QueueChanged { .. })
                );
                log.write(*event);
                if requeued {
                    kept.prune(fanout);
                }
            }
            Some(HostSaid::Event(StreamItem::Lagged { dropped })) => fanout.lost(dropped),
            Some(HostSaid::AgentEvent(told)) => {
                agents.take(&told.agent, at, Told::Item(told.call));
            }
            Some(HostSaid::AgentClosed(closed)) => agents.take(&closed.agent, at, Told::Closed),
            Some(HostSaid::State(state)) => change = Some(*state),
            Some(HostSaid::Warn(warned)) => {
                warned_last = Some(warned.message.clone());
                log.write(warning(warned));
            }
            Some(HostSaid::Moved(to, answering)) => {
                seen.send_modify(|seen| goes(seen, &to, answering));
                // Nothing more is said here, and whoever reads it is to look why.
                fanout.release();
            }
            // Of a slash command that is over, or that nobody ran.
            Some(_) | None => {}
        }
        seen.send_modify(|seen| {
            if let Some(change) = change {
                let activity = change.activity.as_ref();
                let ends = activity.is_some_and(|activity| activity.phase == Phase::Ended);
                seen.merge(change, fanout);
                if ends {
                    // A host that warns of something and ends says why.
                    seen.life.ends(warned_before);
                }
            }
            seen.starting &= turn.is_none();
            seen.turn = turn.or_else(|| seen.turn.take());
            seen.taken += 1;
        });
    }
    // First, so that whoever sees a stream end finds the session over.
    seen.send_modify(|seen| {
        seen.over = true;
        seen.life.is_cut_off();
    });
    fanout.release();
    agents.end();
    slash.end();
}

/// Remember where the session went, which the host says to have this surface go there.
fn goes(seen: &mut Seen, to: &SwitchTo, answering: Answering<SwitchTo>) {
    match to {
        SwitchTo::Stored(StoredSession { id, .. }) => {
            let id = SessionId::from(id.as_str());
            seen.life.moves(id.clone());
            answering.answer(&Switched::new(id));
        }
        _ => answering.refuse(&cannot("make a session of its own")),
    }
}

/// What the host warns this client of outside any slash command. It is in no log, and is
/// shown with the events all the same: a warning of the session is one of them.
fn warning(warned: WarnParams) -> Event {
    let payload = CommittedPayload::Warning {
        code: "host".to_owned(),
        message: warned.message,
        hint: Some(warned.hint),
    };
    let mut event = Event::committed(0, String::new(), payload);
    event.stamp = None;
    event
}

/// Whether the events tell that `turn` has ended.
fn told_end_of(fanout: &Fanout, turn: &TurnId) -> bool {
    let ended = |payload: &EventPayload| match payload {
        EventPayload::TurnFinished { turn_id, .. } => (turn_id == turn).then_some(()),
        _ => None,
    };
    fanout.newest(ended).is_some()
}

/// What the model said last in `turn`, which has ended.
fn reply_of(fanout: &Fanout, turn: &TurnId) -> Option<String> {
    let mut ended = false;
    fanout
        .newest(|payload| match payload {
            EventPayload::TurnFinished { turn_id, .. } if turn_id == turn => {
                ended = true;
                None
            }
            _ if !ended => None,
            EventPayload::ModelResponse { blocks, .. } => Some(Some(
                blocks
                    .iter()
                    .filter_map(|block| match block {
                        AssistantBlock::Text(block) => Some(block.text.as_str()),
                        _ => None,
                    })
                    .collect(),
            )),
            // What the last message asked was not answered.
            EventPayload::UserMessage { .. }
            | EventPayload::OutsideMessage { .. }
            | EventPayload::DeveloperMessage { .. }
            | EventPayload::HookContext { .. }
            | EventPayload::TurnStarted { .. } => Some(None),
            _ => None,
        })
        .flatten()
}

fn cannot(what: &str) -> Error {
    Error::Invalid(format!("this session handle cannot {what}"))
}

#[async_trait]
impl SessionRef for RemoteSession {
    fn id(&self) -> SessionId {
        self.id.clone()
    }

    fn depth(&self) -> u8 {
        0
    }

    /// As it is: what is held back is known to the host alone, which takes it out of all that
    /// it says, its errors too.
    fn redact_text(&self, text: &str) -> String {
        text.to_owned()
    }

    fn model(&self) -> String {
        self.told(|state| Some(state.model.as_ref()?.name.clone()))
            .unwrap_or_default()
    }

    fn main_model(&self) -> Option<String> {
        self.told(|state| state.model.as_ref()?.main.clone())
    }

    fn cwd(&self) -> Option<PathBuf> {
        self.told(|state| state.session.as_ref()?.cwd.clone())
    }

    fn background(&self) -> Option<Arc<dyn BackgroundProcesses>> {
        Some(Arc::new(jobs::Jobs(Weak::clone(&self.me))))
    }

    fn sandbox(&self) -> Option<SandboxPosture> {
        self.told(|state| state.guard.as_ref()?.sandbox.clone())
    }

    fn read_denied(&self) -> Option<Vec<PathBuf>> {
        self.told(|state| state.session.as_ref()?.read_denied.clone())
    }

    fn approval_report(&self) -> Option<ApprovalReport> {
        self.told(|state| state.guard.as_ref()?.approvals.clone())
    }

    fn reasoning(&self) -> ReasoningInfo {
        self.told(|state| Some(state.model.as_ref()?.reasoning.clone()))
            .unwrap_or_default()
    }

    fn title(&self) -> Option<String> {
        self.told(|state| state.session.as_ref()?.title.clone())
    }

    fn activity(&self) -> Activity {
        let seen = self.seen.borrow();
        let ended = seen.is_over();
        let fanout = &self.log.fanout;
        // One that ran when this surface joined began before the events that it is told.
        let state = seen.state.activity.as_ref();
        let told = state.filter(|_| seen.turn.is_none());
        let began = told.and_then(|told| told.turn_started_at_ms);
        let ran = began.map(|began| now_ms().saturating_sub(began));
        Activity::default()
            .with_busy(!(ended || seen.over) && seen.busy())
            .with_ended(ended)
            .with_turn_ms(fanout.turn_ms().or(ran))
            .with_turn_started_at_ms(fanout.turn_started_at_ms().or(began))
            .with_last(seen.last.clone())
            .with_surfaces(Some(seen.state.surfaces.unwrap_or(1)))
            .with_workflow(state.and_then(|state| state.workflow.clone()))
    }

    fn standing(&self) -> Standing {
        self.stands(&self.seen.borrow())
    }
}

#[async_trait]
impl SessionOps for RemoteSession {
    async fn models(&self, refresh: bool) -> Result<ModelOffers> {
        self.call(ReadModels::new(refresh)).await
    }

    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(cannot("start an agent"))
    }

    /// As the host listed them last. It has not yet when it was only just joined.
    async fn agents(&self) -> Result<Vec<AgentInfo>> {
        let mut seen = self.seen.subscribe();
        let seen = seen
            .wait_for(|seen| seen.over || seen.state.agents.is_some())
            .await
            .map_err(|_| lost())?;
        match &seen.state.agents {
            Some(agents) => Ok(agents.list.clone()),
            None => Err(self.gone(&seen)),
        }
    }

    async fn agent(&self, id: &str) -> Result<Option<Arc<dyn ChildHandle>>> {
        let listed = self.agents().await?;
        let info = listed.into_iter().find(|agent| agent.id == id);
        Ok(info.map(|info| Arc::new(Agent::new(Weak::clone(&self.me), info)) as _))
    }

    fn agent_load(&self) -> AgentLoad {
        self.told(|state| Some(state.agents.as_ref()?.load))
            .unwrap_or_default()
    }

    async fn rename(&self, title: &str) -> Result<()> {
        self.call(Set::Name(title.to_owned())).await.map(drop)
    }

    async fn record_take(&self, take: ForkTake) -> Result<()> {
        self.call(take).await.map(drop)
    }

    async fn complete(&self, typed: &str) -> Result<Completions> {
        self.typed_in().take();
        self.call(Complete::file(typed)).await
    }

    async fn complete_reference(&self, typed: &str) -> Result<Completions> {
        self.typed_in().take();
        self.call(Complete::reference(typed)).await
    }

    async fn complete_session(&self, typed: &str, all: bool) -> Result<Completions> {
        self.typed_in().take();
        self.call(Complete::session(typed, all)).await
    }
}

/// A handoff that the host is writing. Whoever stops waiting for it wants it stopped, which
/// the host cannot see.
struct Writing<'a> {
    client: &'a Client,
    over: bool,
}

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        if !self.over {
            // Nobody waits for the answer, and a host that cannot be told is gone.
            let _ = self
                .client
                .begin(StopHandoff::new(), lane_of::<StopHandoff>());
        }
    }
}

impl RemoteSession {
    /// A file that comes in parts. `ask` is the call for the one from that many bytes on.
    async fn parts<C: Call<Reply = BlobPart>>(&self, ask: impl Fn(u64) -> C) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        loop {
            let read = bytes.len() as u64;
            let part = self.call(ask(read)).await?;
            let more = STANDARD.decode(&part.data_b64);
            bytes.extend(more.map_err(|error| Error::Decode(error.to_string()))?);
            match part.next {
                None => return Ok(bytes),
                Some(next) if next == bytes.len() as u64 && next > read => {}
                Some(_) => {
                    let problem = "the session's host skipped a part of the file";
                    return Err(Error::Decode(problem.to_owned()));
                }
            }
        }
    }
}

#[async_trait]
impl SessionDriver for RemoteSession {
    async fn ask(&self, task: &str) -> Result<String> {
        let turn = self.send(Input::new(task)).await?;
        let mut seen = self.seen.subscribe();
        // A turn that ends just before another one starts may never be the last one that
        // is told of, so the log is what says how it went.
        let seen = seen
            .wait_for(|seen| {
                let last = seen.last.as_ref().map(|last| &last.turn_id);
                seen.over || !seen.busy() || last == Some(&turn)
            })
            .await
            .map_err(|_| lost())?;
        let reason = self.log.fanout.newest(|payload| match payload {
            EventPayload::TurnFinished {
                turn_id, reason, ..
            } if *turn_id == turn => Some(*reason),
            _ => None,
        });
        match reason {
            Some(TurnReason::Error) => Err(Error::Other(format!(
                "session {} could not finish the turn",
                self.id
            ))),
            Some(reason) => {
                crate::child::answered(&self.id, reply_of(&self.log.fanout, &turn), reason)
            }
            None if seen.over => Err(self.gone(&seen)),
            None => Err(Error::Other(format!(
                "session {} never read the message",
                self.id
            ))),
        }
    }

    async fn send(&self, input: Input) -> Result<TurnId> {
        let message = self.message();
        let first = Arc::clone(&self.turnstile).lock_owned().await;
        let (wire, attached) = MessageBody::of(input);
        let (files, hashes) = self.upload(&attached).await?;
        let sent = SendInput::of(wire).with_attachments(files);
        let sent = message.hand_over(first, sent, |sent| &sent.turn_id).await?;
        self.keep(attached, hashes);
        Ok(sent.turn_id)
    }

    async fn steer(&self, input: Input) -> Result<Delivery> {
        let message = self.message();
        let first = Arc::clone(&self.turnstile).lock_owned().await;
        let (wire, attached) = MessageBody::of(input);
        let (files, hashes) = self.upload(&attached).await?;
        let steered = SteerInput::of(wire).with_attachments(files);
        let steered = message
            .hand_over(first, steered, |steered| &steered.turn_id)
            .await?;
        self.keep(attached, hashes);
        match steered.delivery {
            DeliveryKind::Steered => Ok(Delivery::Steered(steered.turn_id)),
            DeliveryKind::Queued => Ok(Delivery::Queued(steered.turn_id)),
            _ => Err(Error::Other(
                "the message went somewhere unknown".to_owned(),
            )),
        }
    }

    async fn resolve_approval(&self, id: &ApprovalId, decision: ApprovalDecision) -> Result<()> {
        let answer = Answer::Approval {
            approval_id: id.clone(),
            decision,
        };
        self.call(answer).await.map(drop)
    }

    async fn permissions(&self) -> Result<PermissionReport> {
        self.told(|state| state.permissions.clone())
            .ok_or_else(|| cannot("report its permissions"))
    }

    async fn check_permissions(&self, line: &str) -> Result<PermissionCheck> {
        self.call(CheckPermissions::new(line)).await
    }

    async fn check_glob(
        &self,
        permission_id: &PermissionId,
        item: usize,
        glob: &str,
    ) -> Result<GlobCheck> {
        let item = u32::try_from(item).unwrap_or(u32::MAX);
        self.call(CheckGlob::new(permission_id.clone(), item, glob))
            .await
    }

    async fn set_permission_mode(&self, mode: PermissionMode) -> Result<()> {
        self.call(Set::Mode(mode)).await.map(drop)
    }

    async fn set_budget(&self, cost_micros: Option<u64>) -> Result<()> {
        self.call(SetBudget::new(cost_micros)).await.map(drop)
    }

    async fn resolve_grant(&self, id: &GrantId, decision: GrantDecision) -> Result<()> {
        let answer = Answer::Grant {
            grant_id: id.clone(),
            decision,
        };
        self.call(answer).await.map(drop)
    }

    async fn resolve_permission(&self, id: &PermissionId, answer: PermissionAnswer) -> Result<()> {
        let answer = Answer::Permission {
            permission_id: id.clone(),
            answer,
        };
        self.call(answer).await.map(drop)
    }

    /// The host writes the entries, so that there is one that does whoever answers, and
    /// `_write` is of no use. A write that fails is told as a warning among the events.
    async fn resolve_permission_always(
        &self,
        id: &PermissionId,
        patterns: Vec<PermissionPattern>,
        _write: BoxFuture<'static, Result<()>>,
    ) -> Result<()> {
        self.resolve_permission(id, PermissionAnswer::Always(patterns))
            .await
    }

    async fn resolve_question(&self, id: &QuestionId, reply: QuestionReply) -> Result<()> {
        let answer = Answer::Question {
            question_id: id.clone(),
            reply,
        };
        self.call(answer).await.map(drop)
    }

    async fn subscribe(&self, since: Option<u64>) -> Result<EventStream> {
        self.log.subscribe(&self.client, since, |asked| asked).await
    }

    async fn watch(&self, from: WatchFrom) -> Result<Watched> {
        self.log.watch(&self.client, from, |asked| asked).await
    }

    fn set_in_view(&self, in_view: bool) {
        let present = Present::new(ClientKind::Surface, in_view);
        // Nobody waits for the answer, and a host that cannot be told is gone.
        let _ = self.client.begin(present, lane_of::<Present>());
    }

    async fn history(&self, before: u64, limit: usize) -> Result<HistoryPage> {
        self.call(History::new(before).with_limit(Some(limit)))
            .await
    }

    async fn take_queued(&self, id: &QueueId) -> Result<Input> {
        // The host only names the files, so without a copy the message would come back
        // without them.
        let files = self.kept.of(id, &self.log.fanout).map_err(|names| {
            Error::Invalid(format!(
                "message {id} cannot be taken back with its files: {}",
                names.join(", ")
            ))
        })?;
        let taken = self.call(TakeQueued::new(id.clone())).await?;
        // The host held them again for this surface, which uploads them when it sends them.
        let mut held = Uploaded::to(&self.client);
        for file in taken.attachments {
            held.add(file.attachment_id);
        }
        Ok(taken.message.into_input(files))
    }

    async fn drop_queued(&self, id: &QueueId) -> Result<()> {
        self.call(DropQueued::new(id.clone())).await.map(drop)
    }

    async fn send_unsent(&self, id: &QueueId) -> Result<TurnId> {
        let message = self.message();
        let first = Arc::clone(&self.turnstile).lock_owned().await;
        let sent = SendUnsent::new(id.clone());
        let sent = message.hand_over(first, sent, |sent| &sent.turn_id).await?;
        Ok(sent.turn_id)
    }

    async fn retry_turn(&self) -> Result<TurnId> {
        let _first = self.turnstile.lock().await;
        self.call(RetryTurn::new()).await.map(|sent| sent.turn_id)
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        self.log
            .since(
                &self.client,
                0,
                |asked| asked,
                |fanout, _| fanout.snapshot(),
            )
            .await
    }

    async fn interrupt(&self) -> Result<()> {
        self.interrupt_as(Interrupt::default()).await
    }

    async fn interrupt_run(&self) -> Result<()> {
        self.interrupt_as(Interrupt::default().with_run(true)).await
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        let mut seen = self.seen.subscribe();
        let seen = seen
            .wait_for(|seen| seen.over || !seen.busy())
            .await
            .map_err(|_| lost())?;
        if seen.over || seen.has_ended() {
            return Err(self.gone(&seen));
        }
        seen.last.as_deref().cloned().ok_or_else(|| {
            Error::Invalid(format!(
                "session {} has finished no turn to report",
                self.id
            ))
        })
    }

    async fn set_reasoning(&self, effort: Option<&str>) -> Result<ReasoningInfo> {
        self.call(Set::Effort(effort.map(ToOwned::to_owned)))
            .await?;
        Ok(self.reasoning())
    }

    async fn set_model(&self, spec: &str) -> Result<ModelInfo> {
        self.call(Set::Model(spec.to_owned())).await?;
        let name = self.model();
        let (now_provider, now_model) = name.split_once('/').unwrap_or(("", &name));
        // Only the log says what encodes for it, and a session with no turn has none.
        let api = self.log.fanout.newest(|payload| match payload {
            EventPayload::ModelChanged {
                provider,
                model,
                api,
                ..
            } if provider == now_provider && model == now_model => Some(api.clone()),
            _ => None,
        });
        Ok(ModelInfo::new(
            now_provider,
            now_model,
            api.unwrap_or_default(),
        ))
    }

    async fn handoff(&self, next: &str, to: &HandoffTo) -> Result<HandoffDraft> {
        let mut writing = Writing {
            client: &self.client,
            over: false,
        };
        let draft = self.call(WriteHandoff::new(next, to.clone())).await;
        writing.over = true;
        draft
    }

    async fn reload(&self) -> Result<ReloadReport> {
        self.call(Reload::default()).await
    }

    async fn apply_config(&self) -> Result<ConfigApplied> {
        self.call(Apply::default()).await
    }

    async fn run_shell(&self, command: &str) -> Result<CallId> {
        self.typed_in().take();
        Ok(self.call(RunShell::new(command)).await?.shell_id)
    }

    async fn change_views(&self) -> Result<Vec<ChangeView>> {
        Ok(self.call(ReadChangeViews::default()).await?.views)
    }

    async fn changes(&self, view: &ChangeView) -> Result<ChangeSet> {
        self.call(ReadChanges::new(view.clone())).await
    }

    async fn spending_report(&self) -> Result<Option<SpendingReport>> {
        Ok(self.call(ReadSpending::default()).await?.report)
    }

    async fn workflow(&self) -> Result<Option<WorkflowLook>> {
        self.call(ReadWorkflowRun::default()).await.map(Some)
    }

    async fn stop_workflow(&self) -> Result<bool> {
        self.call(StopWorkflow::default()).await.map(|_| true)
    }

    async fn spending_totals(&self) -> Result<Option<SpendingTotals>> {
        Ok(self.call(ReadSpendingTotals::default()).await?.totals)
    }

    async fn context_use(&self) -> Result<ContextUse> {
        self.call(ReadContextUse::default()).await
    }

    async fn read_output(&self, seq: u64, offset: u64, limit: Option<usize>) -> Result<OutputPart> {
        self.call(ReadOutput::new(seq, offset).with_limit(limit))
            .await
    }

    fn widgets(&self) -> Vec<ShownWidget> {
        let seen = self.seen.borrow();
        seen.state.widgets.clone().unwrap_or_default()
    }

    async fn press_widget(&self, widget: &str, id: &str) -> Result<WidgetAnswer> {
        self.call(PressWidget::new(widget, id)).await
    }

    async fn read_blob(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        self.parts(|read| ReadBlob::new(blob.clone(), read)).await
    }

    async fn changed_content(
        &self,
        set: &ChangeSet,
        file: usize,
        side: ChangeSide,
    ) -> Result<Vec<u8>> {
        let set = set
            .only(file)
            .ok_or_else(|| Error::Invalid("there is no such file in the set".to_owned()))?;
        self.parts(|read| ReadChangedContent::new(set.clone(), side, read))
            .await
    }

    async fn command_changes(&self, calls: &[String]) -> Result<Vec<ChangeSet>> {
        let asked = ReadCommandChanges::new(calls.to_vec());
        Ok(self.call(asked).await?.sets)
    }

    async fn file_changes(&self, set: &ChangeSet, file: usize, around: u32) -> Result<FileDiff> {
        let Some(set) = set.only(file) else {
            return Err(Error::Invalid(
                "there is no such file in the set".to_owned(),
            ));
        };
        self.call(ReadFileChanges::new(set).with_around(around))
            .await
    }

    async fn system_prompt(&self) -> Result<PromptReport> {
        match self.call(ReadData::Prompt).await? {
            Data::Prompt { report } => Ok(report),
            _ => Err(Error::Decode(
                "the session's host answered with something else than its prompt".to_owned(),
            )),
        }
    }
}
