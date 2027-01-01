//! When a host ends by itself.

use std::sync::Arc;
use std::time::Duration;

use servo_agent_core::connection::{Attendance, Door, Left};
use servo_agent_core::{Closer, LastTurn, OnDisconnect};
use servo_agent_plugin_sdk::{EndReason, SessionHandle, Sessions, TurnId};
use tokio::sync::watch;
use tokio::time::{Instant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use super::newest::Newest;

/// How often the session is looked at while nobody is there. No event says that it has become
/// empty.
const LOOK: Duration = Duration::from_millis(250);

/// How long a host waits for whoever it needs.
#[derive(Clone, Copy, Debug)]
pub(super) struct Patience {
    /// How long an empty session that no surface holds stays. A slash command that is at work
    /// with nobody there has as long too, and then counts as one that hangs.
    pub(super) empty: Duration,
    /// How long the terminal that the host was started for has to arrive. It can be killed
    /// before it does.
    pub(super) first: Duration,
    /// Whether the session ends with whoever has it, however that goes and whatever is in the
    /// session. Nobody else would come back to it.
    pub(super) owned: bool,
}

impl Patience {
    /// That of the agent of a program, which is there or is gone.
    pub(super) const OF_A_PROGRAM: Self = Self {
        empty: Duration::ZERO,
        first: Duration::from_secs(5),
        owned: true,
    };
}

impl Default for Patience {
    fn default() -> Self {
        Self {
            empty: Duration::from_secs(15 * 60),
            first: Duration::from_secs(60),
            owned: false,
        }
    }
}

/// What a host looks at to see whether its session still has a reason to run, and what ends
/// it.
pub(super) struct Staying {
    pub(super) session: Arc<dyn SessionHandle>,
    pub(super) closer: Closer,
    pub(super) sessions: Arc<dyn Sessions>,
    pub(super) attendance: watch::Receiver<Attendance>,
    pub(super) door: Door,
    /// What the user has a session do whose last terminal is lost. It reads a file.
    pub(super) on_disconnect: Arc<dyn Fn() -> OnDisconnect + Send + Sync>,
    pub(super) patience: Patience,
    /// Whether a newer Servo was installed meanwhile.
    pub(super) newest: Newest,
}

/// Since when the session is empty with nobody there who holds it, and what had been done in it by then.
struct Empty {
    since: Instant,
    done: Done,
}

/// How far a session has come: whether it was used at all, and the turn that ended last.
type Done = (bool, Option<TurnId>);

/// Whether somebody is there for whom a session with nothing to do stays.
type Held = fn(&Attendance) -> bool;

/// What came of doing what the user wants done when the last terminal is lost.
enum Lost {
    /// Nothing more is taken in, and the session ends. A last turn stays the last until then.
    Ends(EndReason, Option<LastTurn>),
    GoesOn,
    /// Somebody is there, or somebody may be.
    NotAlone,
}

impl Staying {
    /// Keep the session for as long as it has a reason to run and nobody says `stop`, and
    /// then end it. Says how it ended.
    pub(super) async fn keep(mut self, stop: CancellationToken) -> EndReason {
        let (reason, _last) = tokio::select! {
            () = stop.cancelled() => (self.stopped(), None),
            over = self.until_over() => over,
        };
        let _ = self.sessions.close(self.session, reason).await;
        reason
    }

    /// How the session ends when it is stopped now.
    fn stopped(&self) -> EndReason {
        match self.session.activity().busy {
            true => EndReason::Interrupted,
            false => EndReason::Completed,
        }
    }

    /// Wait until nobody needs the session and nothing more is taken in, and say how it ends.
    async fn until_over(&mut self) -> (EndReason, Option<LastTurn>) {
        let mut look = tokio::time::interval(LOOK);
        look.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut empty: Option<Empty> = None;
        // Whether what the user wants done for the terminal that was lost last is done.
        let mut settled = false;
        let begun = Instant::now();
        // Since when no surface holds the session.
        let mut alone: Option<Instant> = None;
        loop {
            // Somebody else ended it. What it is served with can be held for longer, by the
            // session that it took the place of.
            if self.session.activity().ended {
                return (EndReason::Completed, None);
            }
            // Nothing more of it would be kept, and nobody is to think that it is.
            if self.closer.log_failure().is_some() {
                return (EndReason::Error, None);
            }
            let now = *self.attendance.borrow_and_update();
            if now.surfaces > 0 {
                settled = false;
            } else {
                let gone = match self.patience.owned {
                    true => now.left.is_some() || begun.elapsed() >= self.patience.first,
                    false => now.left == Some(Left::Lost),
                };
                if gone && !settled {
                    match self.lost().await {
                        Lost::Ends(reason, last) => return (reason, last),
                        Lost::GoesOn => settled = true,
                        Lost::NotAlone => {}
                    }
                }
            }
            let used = self.session.standing().used;
            let renews = used && !self.patience.owned && self.newest.is_newer().await;
            let held: Held = match (used, renews) {
                // Nothing of it is stored, so no surface could open it again.
                (false, _) => |now| now.surfaces > 0,
                (true, false) => |now| now.holding > 0,
                (true, true) => |now| now.pinning > 0,
            };
            if held(&now) {
                (empty, alone) = (None, None);
            } else {
                let alone = *alone.get_or_insert_with(Instant::now);
                let hangs = alone.elapsed() >= self.patience.empty;
                empty = self.empty_since(empty, hangs);
                if let Some(Empty { since, done }) = &empty
                    && (renews || since.elapsed() >= self.stays(done, now))
                    && self.ends_empty(done.clone(), hangs, held).await
                {
                    return (EndReason::Completed, None);
                }
            }
            tokio::select! {
                _ = look.tick() => {}
                // Nobody is served any more, so the session has ended.
                changed = self.attendance.changed() => if changed.is_err() {
                    return (EndReason::Completed, None);
                },
            }
        }
    }

    /// How long a session stays that is empty and that no surface holds.
    fn stays(&self, (used, _): &Done, now: Attendance) -> Duration {
        let Patience { empty, first, .. } = self.patience;
        match (now.left, used) {
            (_, true) if now.surfaces > 0 => empty,
            (Some(_), true) => empty,
            // There is nothing in it to come back to.
            (Some(_), false) => Duration::ZERO,
            (None, true) => empty.max(first),
            (None, false) => first,
        }
    }

    /// Since when the session is empty. Whatever is done in it starts that over, however
    /// short it was.
    fn empty_since(&self, before: Option<Empty>, hangs: bool) -> Option<Empty> {
        let done = done_when_empty(&*self.session, &self.attendance, hangs)?;
        Some(match before {
            Some(empty) if empty.done == done => empty,
            _ => Empty {
                since: Instant::now(),
                done,
            },
        })
    }

    /// Take nobody and nothing more in, if the session is still empty, nothing was done in
    /// it since `done`, and it is not `held` by a surface.
    async fn ends_empty(&self, done: Done, hangs: bool, held: Held) -> bool {
        let (session, attendance) = (Arc::clone(&self.session), self.attendance.clone());
        let closer = self.closer.clone();
        let still = move || done_when_empty(&*session, &attendance, hangs) == Some(done);
        self.door
            .shut(held, async move { closer.shut_if(still).await })
            .await
    }

    /// Do what the user wants done when the last terminal is lost.
    async fn lost(&mut self) -> Lost {
        let asked = Arc::clone(&self.on_disconnect);
        let wanted = match self.patience.owned {
            // The user's config is not about the agent of a program.
            true => Ok(OnDisconnect::Stop),
            false => tokio::task::spawn_blocking(move || asked()).await,
        };
        if self.attendance.borrow().surfaces > 0 {
            return Lost::NotAlone;
        }
        let mut last = None;
        match wanted.unwrap_or_default() {
            OnDisconnect::Stop => {}
            OnDisconnect::FinishTurn if self.session.activity().turn_started_at_ms.is_none() => {}
            OnDisconnect::FinishTurn => {
                let turn = last.insert(self.closer.last_turn());
                tokio::select! {
                    () = turn.over() => {}
                    _ = self.attendance.wait_for(|now| now.surfaces > 0) => {
                        return Lost::NotAlone;
                    }
                }
            }
            _ => return Lost::GoesOn,
        }
        if !self.door.shut(|now| now.surfaces > 0, async { true }).await {
            return Lost::NotAlone;
        }
        let reason = match last {
            Some(_) => EndReason::Completed,
            None => self.stopped(),
        };
        Lost::Ends(reason, last)
    }
}

/// How far `session` has come, unless something is at work in it. A slash command is not when
/// it `hangs`.
fn done_when_empty(
    session: &dyn SessionHandle,
    attendance: &watch::Receiver<Attendance>,
    hangs: bool,
) -> Option<Done> {
    let standing = session.standing();
    let at_work = !hangs && attendance.borrow().commands > 0;
    let last = session.activity().last.map(|turn| turn.turn_id.clone());
    (standing.empty && !at_work).then_some((standing.used, last))
}

#[cfg(test)]
mod tests;
