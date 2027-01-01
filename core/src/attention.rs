//! When a session wants its owner's attention: that a turn stopped with an error, and that
//! the work they asked for is over.
//!
//! This is the one place that decides either. A surface turns what is broadcast here into
//! a notification, and `servo run` asks the same rule whether its work is over.

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use servo_agent_plugin_sdk::{
    AttentionKind, BackgroundProcesses, EventPayload, OwnerNeed, OwnerNews, Standing,
    StatusContribution, StopKind, StoppedBy, TransientPayload, TurnReason,
};
use tokio::time::Instant;
use tokio_util::task::AbortOnDropHandle;

use crate::actor::OwnWork;
use crate::agents::AgentTable;
use crate::background::Background;
use crate::clock::now_ms;
use crate::events::{Emitter, Fanout};
use crate::session::{OwnerRequests, RunAtWork};

/// How often plugins are asked whether they wait for the owner.
const LOOK: Duration = Duration::from_secs(1);

/// Tells the owner of a session what wants their attention.
///
/// It says nothing until a session speaks through it, and nothing when that session has
/// nobody to ask, as a headless run has not.
#[derive(Clone, Default)]
pub(crate) struct Attention(Arc<Shared>);

#[derive(Default)]
struct Shared {
    voice: OnceLock<Voice>,
    /// What plugins may be waiting for the owner with.
    statuses: Mutex<Vec<Arc<dyn StatusContribution>>>,
    /// The work in hand, until it has been found to be over.
    work: Mutex<Option<Work>>,
}

/// The session an owner looks at.
struct Voice {
    emitter: Emitter,
    owner: Weak<OwnerRequests>,
}

impl Attention {
    /// Have everything be said on the session that `emitter` writes for and `owner`
    /// answers. The first session to ask keeps it.
    pub(crate) fn speak_through(&self, emitter: Emitter, owner: &Arc<OwnerRequests>) {
        let owner = Arc::downgrade(owner);
        let _ = self.0.voice.set(Voice { emitter, owner });
    }

    /// Whether anybody is there to be told.
    fn attended(&self) -> bool {
        self.voice().is_some()
    }

    fn voice(&self) -> Option<&Voice> {
        self.0.voice.get().filter(|voice| {
            let owner = voice.owner.upgrade();
            owner.is_some_and(|owner| owner.report().asks)
        })
    }

    pub(crate) fn watch_statuses(&self, statuses: Vec<Arc<dyn StatusContribution>>) {
        *self.statuses() = statuses;
    }

    fn statuses(&self) -> MutexGuard<'_, Vec<Arc<dyn StatusContribution>>> {
        self.0
            .statuses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The owner said something at `when`, to the session or to an agent, so the work in
    /// hand counts from there.
    ///
    /// Told only once it has reached whoever it was for: what the owner takes back, or an
    /// agent refuses, asked for nothing. The work can have moved on by then, so what has
    /// happened since `when` still holds.
    pub(crate) fn owner_spoke(&self, when: Moment) {
        let mut held = self.work();
        let work = held.get_or_insert_with(|| Work::since(when));
        if work.since.at < when.at {
            work.since = when;
        }
        work.over = work.over.filter(|over| over.at > when.at);
    }

    /// A turn starts, for a message `sent` then if it is for one. With no work in hand it
    /// is work of its own, as a wake's is in a session that was opened again.
    ///
    /// What no turn has read of the work is only what `agents` do. With none left, the owner
    /// stopped them, which nothing tells the session, so that part is dropped here.
    pub(crate) fn turn_starts(&self, sent: Option<Moment>, agents: &AgentTable) {
        let mut held = self.work();
        if agents.live() == 0 && !agents.has_unread() {
            *held = held.and_then(|work| work.read.map(|since| Work { since, ..work }));
        }
        held.get_or_insert_with(|| Work::since(sent.unwrap_or_else(Moment::now)));
    }

    /// Take in how the latest turn ended. `unread` is when its message was sent, if a
    /// plugin refused it, so that the session never read it.
    pub(crate) fn turn_over(&self, ended: Ended, unread: Option<Moment>) {
        let mut held = self.work();
        let Some(work) = &mut *held else {
            return;
        };
        // Such a message is no part of work that was there without it.
        if ended == Ended::Well && unread.is_some_and(|sent| sent != work.since) {
            return;
        }
        if unread.is_none() {
            work.read = Some(work.since);
        } else if ended == Ended::Well {
            // It can have waited behind a command of the owner's, and nothing was done for it.
            work.since = Moment::now();
        }
        work.over = (ended == Ended::Well).then(Moment::now);
    }

    /// Take the work in hand, unless the owner has said more since it was `judged`.
    fn take(&self, judged: Work) -> bool {
        self.work()
            .take_if(|work| work.since == judged.since)
            .is_some()
    }

    fn work(&self) -> MutexGuard<'_, Option<Work>> {
        self.0.work.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Announce each wait of a plugin until the handle is dropped, if anybody is there.
    ///
    /// On a task of its own, because what waits can be holding up a turn.
    pub(crate) fn follow_statuses(&self) -> Option<AbortOnDropHandle<()>> {
        if !self.attended() {
            return None;
        }
        let attention = self.clone();
        Some(AbortOnDropHandle::new(tokio::spawn(async move {
            let mut waiting = HashSet::new();
            loop {
                tokio::time::sleep(LOOK).await;
                waiting = attention.look(&waiting);
            }
        })))
    }

    /// Announce each plugin that waits and is not in `before`, and return all that wait.
    fn look(&self, before: &HashSet<String>) -> HashSet<String> {
        // Copied out, so a plugin that is slow to answer holds up no reload.
        let statuses = self.statuses().clone();
        let mut waiting = HashSet::new();
        for status in statuses {
            let asked = catch_unwind(AssertUnwindSafe(|| status.needs_owner()));
            let Ok(need) = asked else {
                // Not asked again before a reload, or it would panic every second.
                self.statuses().retain(|kept| !Arc::ptr_eq(kept, &status));
                continue;
            };
            if let Some(need) = need {
                if !before.contains(status.id()) {
                    self.needs_you(need);
                }
                waiting.insert(status.id().to_owned());
            }
        }
        waiting
    }

    /// Something waits for the owner.
    pub(crate) fn needs_you(&self, need: OwnerNeed) {
        self.say(TransientPayload::Attention {
            kind: AttentionKind::NeedsYou,
            line: need.line().to_owned(),
            work_ms: None,
            agents: None,
        });
    }

    /// A plugin has something to tell.
    pub(crate) fn news(&self, news: OwnerNews) {
        self.say(TransientPayload::Attention {
            kind: news.kind(),
            line: news.line().to_owned(),
            work_ms: None,
            agents: None,
        });
    }

    /// A turn failed, or something stopped it that the owner has to see to.
    pub(crate) fn stopped(&self) {
        self.say(TransientPayload::Attention {
            kind: AttentionKind::Error,
            line: "Stopped: error".to_owned(),
            work_ms: None,
            agents: None,
        });
    }

    fn finished(&self, work_ms: u64, agents: usize) {
        self.say(TransientPayload::Attention {
            kind: AttentionKind::Finished,
            line: format!("Finished in {}", duration(work_ms)),
            work_ms: Some(work_ms),
            agents: Some(agents),
        });
    }

    fn say(&self, payload: TransientPayload) {
        if let Some(voice) = self.voice() {
            voice.emitter.transient(payload);
        }
    }
}

/// A length of time as a person says it: `12s`, `4m 12s`, `1h 04m`.
pub(crate) fn duration(ms: u64) -> String {
    let seconds = ms / 1_000;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3_600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3_600, seconds % 3_600 / 60),
    }
}

/// How a turn that ended counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    /// It did what it could, or a plugin ended it on purpose.
    Well,
    /// It failed, or a limit or a hook fault stopped it.
    WithError,
    /// The owner stopped it.
    ByOwner,
}

impl Ended {
    pub(crate) fn of(reason: TurnReason, by: Option<&StoppedBy>) -> Self {
        let kind = by.and_then(|by| by.kind.as_ref()).map(StopKind::as_str);
        match (reason, kind) {
            (TurnReason::Completed, _) => Self::Well,
            (TurnReason::Interrupted, _) => Self::ByOwner,
            (TurnReason::Stopped, Some(StopKind::LIMIT | StopKind::HOOK_FAULT)) => Self::WithError,
            (TurnReason::Stopped, _) => Self::Well,
            _ => Self::WithError,
        }
    }
}

/// A moment on both clocks: the monotonic one that durations need, and the one agents are
/// stamped with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Moment {
    at: Instant,
    ms: u64,
}

impl Moment {
    pub(crate) fn at(self) -> Instant {
        self.at
    }

    pub(crate) fn now() -> Self {
        Self {
            at: Instant::now(),
            ms: now_ms(),
        }
    }
}

/// Everything since the owner last asked for something, of the session or of an agent.
#[derive(Clone, Copy)]
pub(crate) struct Work {
    since: Moment,
    /// When the last turn ended, if there is anything to say about it.
    over: Option<Moment>,
    /// What it counted from when a turn last read something in it. Only such a turn can
    /// have armed a wake.
    read: Option<Moment>,
}

impl Work {
    fn since(since: Moment) -> Self {
        Self {
            since,
            over: None,
            read: None,
        }
    }
}

/// Whether `payload` records something the owner did in the session.
///
/// No record says who started an agent or another session below this one. A model does it
/// only in a turn, and so after a message, so the first in a log is the owner's. A plugin
/// can too, and its session then counts as used: what is kept needlessly is not lost.
///
/// Text from somewhere else counts, because it was the owner's command that sent it.
///
/// `reasoning.changed` is left out although choosing an effort writes it. A resume and a
/// change of model write it as well, when the model does not take the effort that was
/// chosen, and it does not say which it was.
pub(crate) fn by_owner(payload: &EventPayload) -> bool {
    matches!(
        payload,
        EventPayload::UserMessage { .. }
            | EventPayload::OutsideMessage { .. }
            | EventPayload::MessageQueued { .. }
            | EventPayload::ShellStarted { .. }
            | EventPayload::AgentQueued { .. }
            | EventPayload::ChildSpawned { .. }
            | EventPayload::SessionRenamed {
                generated: false,
                ..
            }
            | EventPayload::SessionReloaded { .. }
            | EventPayload::ModelChanged { .. }
            | EventPayload::PermissionModeChanged { .. }
            | EventPayload::BudgetChanged { .. }
            | EventPayload::PermissionRemembered { .. }
            | EventPayload::PermissionForgotten { .. }
    )
}

/// What a session is busy with itself, as opposed to what it has started.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Busy {
    /// Turns that run or are queued.
    pub(crate) turns: u32,
    /// What the owner has it do between turns: a command, or a move to another model.
    pub(crate) between: u32,
}

impl Busy {
    /// The same once the turn that asks is over.
    pub(crate) fn without_this_turn(self) -> Self {
        Self {
            turns: self.turns.saturating_sub(1),
            ..self
        }
    }
}

/// Follows the work of one session, and says how the session stands.
#[derive(Clone, Default)]
pub(crate) struct Watch {
    /// What the session does for a plugin.
    pub(crate) own: OwnWork,
    pub(crate) attention: Attention,
    pub(crate) background: Option<Arc<Background>>,
    pub(crate) agents: AgentTable,
    pub(crate) fanout: Option<Arc<Fanout>>,
    pub(crate) run: RunAtWork,
    /// Knows what waits for the owner while the model works.
    pub(crate) owner: Weak<OwnerRequests>,
}

impl Watch {
    /// How the session stands. It is not finished before the end of its run is recorded.
    pub(crate) fn standing(&self, busy: impl FnOnce() -> Busy) -> Standing {
        let at_work = self.run.get();
        let standing = self.standing_beside_run(busy);
        let (finished, empty) = (standing.finished, standing.empty);
        standing
            .with_finished(finished && !at_work)
            .with_empty(empty && !at_work)
    }

    /// Whether nothing is at work any more, which is what ends a run.
    pub(crate) fn quiet(&self, busy: impl FnOnce() -> Busy) -> bool {
        self.standing_beside_run(busy).finished
    }

    /// `busy` is read last: a wake that fires and an answer that arrives count the turn
    /// they start before they stop being waited for.
    fn standing_beside_run(&self, busy: impl FnOnce() -> Busy) -> Standing {
        let waited_for = match &self.background {
            Some(background) => background.has_more_to_say(),
            None => self.agents.live() > 0 || self.agents.has_unread(),
        } || self.own.is_waiting();
        let jobs = self
            .background
            .as_ref()
            .is_some_and(|background| !background.active_ids().is_empty());
        // Before the turns: an answer counts the one it starts before the question is gone.
        let is_asking = self.own.is_asking()
            || self
                .owner
                .upgrade()
                .is_some_and(|owner| owner.has_waiting());
        let busy = busy();
        let finished = !waited_for && busy.turns == 0 && !is_asking;
        Standing::default()
            .with_finished(finished)
            .with_empty(finished && !jobs && busy.between == 0 && !self.own.is_held())
            .with_used(self.fanout.as_ref().is_some_and(|fanout| fanout.used()))
    }

    /// The work in hand, if anybody would hear that it is over.
    pub(crate) fn work(&self) -> Option<Work> {
        (*self.attention.work()).filter(|_| self.attention.attended())
    }

    /// Say that `work` is over, unless the owner ended it or knows already that it went
    /// wrong. `false` when they have said more since, and what they said is not over.
    pub(crate) fn over(&self, work: Work) -> bool {
        if !self.attention.take(work) {
            return false;
        }
        let Some(over) = work.over else {
            return true;
        };
        // After the last turn, so its answer was not what the session waited for.
        if self.agents.owner_stopped_since(over.ms) {
            return true;
        }
        let took = over.at.duration_since(work.since.at).as_millis();
        self.attention.finished(
            u64::try_from(took).unwrap_or(u64::MAX),
            self.agents.ended_since(work.since.ms),
        );
        true
    }
}

#[cfg(test)]
pub(crate) mod tests;
