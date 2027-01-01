//! The one wait for the owner, whatever they are asked.

use std::future::pending;
use std::sync::Arc;
use std::time::Duration;

use servo_agent_plugin_sdk::{ApprovalId, GrantId, OnAsk, OwnerNeed, PermissionId, QuestionId};
use tokio::sync::oneshot::error::RecvError;
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::{Answer, OwnerRequests};
use crate::config::OnAskDetached;
use crate::connection::Attendance;

/// Who is at the session, and what the owner wants done with a question while nobody is.
pub(super) struct Watched {
    attendance: watch::Receiver<Attendance>,
    on_ask_detached: Arc<dyn Fn() -> OnAskDetached + Send + Sync>,
}

/// Something the owner was asked, which waits on the desk.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Waiting<'a> {
    Approval(&'a ApprovalId),
    Permission(&'a PermissionId),
    Grant(&'a GrantId),
    Question(&'a QuestionId),
}

/// How long questions have waited for the owner, for a run whose time stands still meanwhile.
#[derive(Debug, Default)]
pub(crate) struct Waited(watch::Sender<Waits>);

#[derive(Clone, Copy, Debug, Default)]
struct Waits {
    /// How many wait now, and since when there has been one.
    open: usize,
    since: Option<Instant>,
    /// How long there was one before that.
    before: Duration,
}

impl Waited {
    /// Count a question until the guard is dropped.
    fn one(self: &Arc<Self>) -> WaitingOne {
        self.0.send_modify(|waits| {
            waits.open += 1;
            waits.since.get_or_insert_with(Instant::now);
        });
        WaitingOne(Arc::clone(self))
    }

    /// How long there was a question by now.
    pub(crate) fn so_far(&self) -> Duration {
        let waits = *self.0.borrow();
        waits.before + waits.since.map_or(Duration::ZERO, |since| since.elapsed())
    }

    /// Wait until it is `at`, moved on by the time that questions have waited since that was
    /// `before`.
    pub(crate) async fn passed(&self, at: Instant, before: Duration) {
        let mut changes = self.0.subscribe();
        loop {
            let waits = *changes.borrow_and_update();
            let more = waits.before.saturating_sub(before);
            let up = async {
                match (waits.since, at.checked_add(more)) {
                    (None, Some(at)) => tokio::time::sleep_until(at).await,
                    _ => pending().await,
                }
            };
            tokio::select! {
                biased;
                _ = changes.changed() => {}
                () = up => return,
            }
        }
    }
}

struct WaitingOne(Arc<Waited>);

impl Drop for WaitingOne {
    fn drop(&mut self) {
        self.0.0.send_modify(|waits| {
            waits.open -= 1;
            if waits.open == 0
                && let Some(since) = waits.since.take()
            {
                waits.before += since.elapsed();
            }
        });
    }
}

impl OwnerRequests {
    /// Says how long questions have waited here.
    pub(crate) fn waited(&self) -> Arc<Waited> {
        Arc::clone(&self.waited)
    }

    /// Have `attendance` say when nobody is there, and `on_ask_detached` what becomes of a
    /// question then. It may read a file. Until this is called, somebody always is.
    pub(crate) fn attended_by(
        &self,
        attendance: watch::Receiver<Attendance>,
        on_ask_detached: Arc<dyn Fn() -> OnAskDetached + Send + Sync>,
    ) {
        let _ = self.watched.set(Watched {
            attendance,
            on_ask_detached,
        });
        self.patience.send_replace(());
    }

    /// Tell the owner that `request` waits for them, and wait until `answer` has what became
    /// of it. That is an error when whoever asked took it back.
    ///
    /// Whoever takes a request off the desk is the one who settles it. So an answer that
    /// comes as the time is up is this one, or whoever gives it hears that it is too late.
    pub(crate) async fn wait<T>(
        &self,
        request: Waiting<'_>,
        answer: &mut oneshot::Receiver<Answer<T>>,
    ) -> Result<Answer<T>, RecvError> {
        let _waiting = self.waited.one();
        tokio::select! {
            biased;
            given = &mut *answer => return given,
            () = self.patience_ends(request) => {}
        }
        self.refuse(request);
        answer.await
    }

    /// Tell the owner that `request` waits for them, and wait for as long as it may.
    pub(super) async fn patience_ends(&self, request: Waiting<'_>) {
        let limit = self.run_says().ask_timeout;
        tokio::select! {
            biased;
            () = self.nobody_comes(request) => {}
            () = async {
                match limit {
                    Some(limit) => tokio::time::sleep(limit).await,
                    None => pending().await,
                }
            } => {}
        }
    }

    /// [`wait`](Self::wait) until `cancel`, and take the request off the desk. `None` when
    /// it was cancelled first.
    ///
    /// Whoever answered before the request left the desk was told that it counts, so it
    /// does, whatever came at the same moment. The asker still reads the token before it
    /// goes on: what the owner allowed for longer than this one time is kept, and nothing
    /// starts for it.
    pub(crate) async fn wait_unless_cancelled<T>(
        &self,
        request: Waiting<'_>,
        mut answer: oneshot::Receiver<Answer<T>>,
        cancel: &CancellationToken,
    ) -> Option<Result<Answer<T>, RecvError>> {
        let given = tokio::select! {
            biased;
            given = self.wait(request, &mut answer) => Some(given),
            () = cancel.cancelled() => None,
        };
        self.forget(request);
        given.or_else(|| answer.try_recv().ok().map(Ok))
    }

    /// Take `request` off the desk, so that nobody can answer it from here on.
    pub(crate) fn forget(&self, request: Waiting<'_>) {
        match request {
            Waiting::Approval(id) => drop(self.approvals().remove(id)),
            Waiting::Permission(id) => drop(self.permissions().remove(id)),
            Waiting::Grant(id) => drop(self.grants().remove(id)),
            Waiting::Question(id) => drop(self.questions().remove(id)),
        }
    }

    /// Wait until nobody has been there for as long as `request` may wait for somebody.
    async fn nobody_comes(&self, request: Waiting<'_>) {
        // This clock stands still while the computer sleeps, so a question that was open then
        // is still open for whoever wakes it.
        let asked = Instant::now();
        let Some(watched) = self.watched.get() else {
            self.tell(request);
            return pending().await;
        };
        let mut attendance = watched.attendance.clone();
        loop {
            if attendance.borrow().surfaces > 0 {
                self.tell(request);
            }
            let alone = attendance.wait_for(|now| now.surfaces == 0).await;
            // Nobody is counted any more once the session is over.
            let Ok(left_at) = alone.map(|now| now.left_at) else {
                return pending().await;
            };
            let patience = self.patience(watched).await;
            if patience != Some(Duration::ZERO) {
                self.tell(request);
            }
            let since = left_at.map_or(asked, |left| left.max(asked));
            // One that is further away than the clock goes never comes.
            let until = patience.and_then(|patience| since.checked_add(patience));
            // Refusing at once is no time that could run out.
            let looked_at = patience != Some(Duration::ZERO);
            let counted = watched.attendance.clone();
            let came = async {
                let came = |now: &Attendance| now.surfaces > 0 || now.left_at != left_at;
                attendance.wait_for(came).await.is_ok()
            };
            tokio::select! {
                biased;
                goes_on = came => if !goes_on {
                    return pending().await;
                },
                () = passed(until, looked_at, counted) => return,
            }
        }
    }

    /// How long a question may wait while nobody is there, if there is an end to that. This
    /// decides it for every kind of question, once each time the last terminal goes.
    async fn patience(&self, watched: &Watched) -> Option<Duration> {
        let run = self.run_says();
        if run.on_ask == Some(OnAsk::Wait) || run.ask_timeout.is_some() {
            return None;
        }
        let wanted = Arc::clone(&watched.on_ask_detached);
        let wanted = tokio::task::spawn_blocking(move || wanted()).await;
        match wanted.unwrap_or_default() {
            OnAskDetached::Wait => None,
            OnAskDetached::Refuse => Some(Duration::ZERO),
            OnAskDetached::After(time) => Some(time),
        }
    }

    fn tell(&self, request: Waiting<'_>) {
        match request {
            Waiting::Approval(id) => self.waits(id, OwnerNeed::Permission),
            Waiting::Permission(id) => self.waits(id, OwnerNeed::Permission),
            Waiting::Grant(id) => self.waits(id, OwnerNeed::Permission),
            Waiting::Question(id) => self.waits(id, OwnerNeed::Question),
        }
    }

    /// Take `request` off the desk and refuse it, unless it is settled already.
    pub(super) fn refuse(&self, request: Waiting<'_>) {
        match request {
            Waiting::Approval(id) => {
                if let Some(request) = self.approvals().remove(id) {
                    request.refuse();
                }
            }
            Waiting::Permission(id) => {
                if let Some(request) = self.permissions().remove(id) {
                    request.refuse();
                }
            }
            Waiting::Grant(id) => {
                if let Some(request) = self.grants().remove(id) {
                    request.refuse();
                }
            }
            Waiting::Question(id) => match self.questions().remove(id) {
                Some(request) => request.refuse(),
                None => self.refuse_later(id),
            },
        }
    }
}

/// Wait until it is `at`, and until whoever is connecting by then has said what they are: it
/// may be a person. They have a few seconds for that. When it may be `looked_at`, it does not
/// pass while a preview shows the question, because whoever reads it may be about to answer.
async fn passed(at: Option<Instant>, looked_at: bool, mut attendance: watch::Receiver<Attendance>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => pending().await,
    }
    let gone = |now: &Attendance| now.arriving == 0 && !(looked_at && now.previews > 0);
    let _ = attendance.wait_for(gone).await;
}

#[cfg(test)]
pub(crate) mod tests;
