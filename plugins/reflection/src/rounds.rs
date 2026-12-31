//! When sessions are read: a while after a session starts, and again and again while it is open.
//!
//! One process does it at a time, and it takes the newest sessions first. Whatever is not read
//! now is read later, so nothing here waits or tells the owner of a failure.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use jiff::Timestamp;
use servo_agent_sdk::{
    FaultPolicy, NoticeKind, PastSession, Result, SessionCtx, SessionEndAnswer, SessionEndHook,
    SessionEndInput, SessionId, SessionOps, SessionStartAnswer, SessionStartHook,
    SessionStartInput, WorkOrigin,
};
use tokio::time::{Instant, sleep};

use crate::kept::now;
use crate::outside;
use crate::pass::{FILES, Hub, NotRead, Reflection};
use crate::review::PURPOSE;
use crate::suggest::{State, Suggestion};

/// How long after the first message the first round comes, so that it does not slow the start
/// down, and a quick question starts none.
const FIRST: Duration = Duration::from_secs(60);
/// How long ago it was used at most, in seconds.
const OLDEST: i64 = 14 * 24 * 60 * 60;
/// The most sessions that a round reads, and the most that it tries to.
const READS: usize = 3;
const ATTEMPTS: usize = 6;
/// The most times that a model may give no use for a session as it is.
const TRIES: u32 = 3;
/// How long one that could not be read is let be.
const LET_BE: Duration = Duration::from_secs(6 * 60 * 60);

/// What a session's start says, in the owner's own words for it.
const NEWS: &str = "Servo's self-improvement has some suggestions, review them with /reflect";

/// Starts the rounds of a session, and ends them with it.
pub(crate) struct Rounds(pub(crate) Arc<Reflection>);

/// Whether a person works in the session. A round costs money, and nobody would see what an
/// automation's changed.
fn is_owners(session: &dyn SessionOps) -> bool {
    matches!(
        session.work_origin(),
        Some(WorkOrigin::Owner | WorkOrigin::Outside)
    )
}

#[async_trait]
impl SessionStartHook for Rounds {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, _: SessionStartInput, ctx: &SessionCtx) -> Result<SessionStartAnswer> {
        let go_on = Ok(SessionStartAnswer::Continue);
        let id = ctx.session_id().clone();
        if !ctx.session().is_some_and(|it| is_owners(it.as_ref())) {
            return go_on;
        }
        if self.0.has_news().await {
            ctx.notice(NoticeKind::Feedback, NEWS);
        }
        let hub = &self.0.hub;
        hub.put(id.clone(), Arc::clone(&self.0));
        let before = hub.lock().timed.insert(id.clone(), ctx.clone());
        if before.is_none() {
            tokio::spawn(rounds(Arc::clone(hub), id));
        }
        go_on
    }
}

#[async_trait]
impl SessionEndHook for Rounds {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, _: SessionEndInput, ctx: &SessionCtx) -> Result<SessionEndAnswer> {
        // A reload ends the old hook and starts the new one, and a pass goes on meanwhile.
        self.0.hub.gone(ctx.session_id());
        Ok(SessionEndAnswer::Continue)
    }
}

async fn rounds(hub: Arc<Hub>, id: SessionId) {
    let mut changes = hub.changes();
    sleep(FIRST).await;
    loop {
        changes.mark_unchanged();
        let open = {
            let mut inner = hub.lock();
            // It can have been left and opened again since the last look.
            let ctx = inner.timed.get(&id).filter(|ctx| !ctx.session_ending());
            let session = ctx.and_then(SessionCtx::session);
            let open = inner.open.get(&id).cloned().zip(session);
            if open.is_none() {
                inner.timed.remove(&id);
            }
            open
        };
        let Some((reflection, session)) = open else {
            return;
        };
        let wait = reflection.until_next();
        if wait.is_zero() {
            let held = reflection.round(session.as_ref()).await;
            hub.lock().held = held;
            // Whatever kept it from looking, it is not tried again at once.
            sleep(FIRST).await;
            continue;
        }
        drop((reflection, session));
        // The settings can have changed, or the session has ended.
        tokio::select! {
            () = sleep(wait) => {}
            _ = changes.changed() => {}
        }
    }
}

/// Whether nothing has happened in `session` for `idle`, and not for too long.
fn has_rested(session: &PastSession, now: i64, idle: Duration) -> bool {
    let idle = i64::try_from(idle.as_secs()).unwrap_or(OLDEST);
    let used = session.updated_at.parse::<Timestamp>();
    used.is_ok_and(|used| (idle..=OLDEST).contains(&(now - used.as_second())))
}

impl Reflection {
    /// Whether there are suggestions that the owner has not heard of. They have after this.
    async fn has_news(&self) -> bool {
        let is_new = |one: &Suggestion| one.state == State::Waits && !one.told;
        if !self.suggestions().iter().any(is_new) {
            return false;
        }
        let told = self.kept.change_suggestions(&self.project, |there| {
            let new = there
                .iter_mut()
                .filter(|one| self.may(one.kind()) && is_new(one));
            // Another session can have told them meanwhile.
            new.map(|one| one.told = true).count() > 0
        });
        told.await.unwrap_or(false)
    }

    /// How long it is until the project's sessions are looked at again, by any process.
    fn until_next(&self) -> Duration {
        let since = now() - self.kept.looked(&self.project);
        // A clock that was set back must not keep it waiting.
        let since = u64::try_from(since).map_or(Duration::MAX, Duration::from_secs);
        self.settings.every.saturating_sub(since)
    }

    /// Read the sessions whose turn it is. Says what kept it from reading one, as the owner
    /// would like to know it.
    pub(crate) async fn round(&self, session: &dyn SessionOps) -> Option<String> {
        let store = self.memories.store();
        // Whoever has it reads the same sessions.
        let _held = self.kept.lock().ok()??;
        self.kept.look(&self.project).ok()?;
        let sessions = session.past_sessions().ok()?.list().await.ok()?;
        if let Some(store) = &store {
            self.make_room(store.as_ref(), &sessions).await;
        }
        let now = now();
        let (mut read, mut attempts, mut held) = (0, 0, None);
        for past in sessions
            .iter()
            // It would learn from the talk about its own suggestions.
            .filter(|past| {
                let ours = [PURPOSE, outside::PURPOSE];
                !past.purpose.as_deref().is_some_and(|it| ours.contains(&it))
            })
            .filter(|past| has_rested(past, now, self.settings.idle))
        {
            if read == READS || attempts == ATTEMPTS {
                break;
            }
            if !self.is_due(past) {
                continue;
            }
            match self.read(store.as_deref(), session, past).await {
                Ok(true) => (read, attempts) = (read + 1, attempts + 1),
                Ok(false) => {}
                Err(why) => {
                    attempts += 1;
                    held.get_or_insert_with(|| held_up(&why));
                    let mut inner = self.hub.lock();
                    inner.failed.insert(past.id.clone(), Instant::now());
                }
            }
        }
        // It comes after the sessions, which the owner waits for more.
        let files = SessionId::from(format!("{FILES}:{}", self.project));
        if held.is_none()
            && !self.was_let_be(&files)
            && let Err(why) = self.look_over(session, &sessions).await
        {
            self.hub.lock().failed.insert(files, Instant::now());
            held = Some(match why {
                NotRead::Limit | NotRead::NoPrice(_) => held_up(&why),
                _ => format!("The project's instructions were not looked over: {why}."),
            });
        }
        held
    }

    /// Whether `id` could not be read a short while ago.
    fn was_let_be(&self, id: &SessionId) -> bool {
        let failed = self.hub.lock().failed.get(id).copied();
        failed.is_some_and(|at| at.elapsed() < LET_BE)
    }

    /// Whether something happened in `past` since it was looked at.
    fn is_due(&self, past: &PastSession) -> bool {
        if self.was_let_be(&past.id) {
            return false;
        }
        // One that cannot be told to have been read is not paid for once more.
        let Ok(about) = self.kept.about(&past.id) else {
            return false;
        };
        about.seen != past.updated_at || (1..TRIES).contains(&about.tries)
    }
}

/// `why` as `/reflect` says it.
fn held_up(why: &NotRead) -> String {
    match why {
        NotRead::Limit => "The daily limit has no room for more. The rest follows on another day, \
             and /reflect setup changes the limit."
            .to_owned(),
        NotRead::NoPrice(_) => {
            format!("A session was not read: {why}. /reflect setup can name another model.")
        }
        _ => format!("A session was not read: {why}."),
    }
}

#[cfg(test)]
mod tests;
