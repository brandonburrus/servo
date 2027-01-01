//! An interrupt, and the messages that are still on their way when it is sent.
//!
//! In one process a message has reached the session before an interrupt that is sent after
//! it. Here an interrupt waits neither for the files of a message nor for one that goes in
//! pieces, so it can find the session without them. What it should have found there is then
//! interrupted by another one, right behind them and ahead of whatever is sent later.

use std::sync::{Arc, OnceLock};

use futures::FutureExt as _;
use servo_agent_plugin_sdk::protocol::connection::Interrupt;
use servo_agent_plugin_sdk::{EventPayload, Result, TurnId};
use tokio::sync::watch;

use super::{RemoteSession, Seen};
use crate::connection::client::lane_of;
use crate::connection::wire::Lane;

/// A message that was queued for the host.
#[derive(Debug)]
pub(super) struct Given {
    /// Its number among everything this end sent.
    number: u64,
    /// Whether the session took it, once the host has answered.
    taken: OnceLock<bool>,
}

/// Lists a message as [`Given`] until it is dropped.
pub(super) struct Giving<'a> {
    seen: &'a watch::Sender<Seen>,
    given: Arc<Given>,
    turn: Option<TurnId>,
}

impl<'a> Giving<'a> {
    pub(super) fn of(seen: &'a watch::Sender<Seen>, number: u64) -> Self {
        let taken = OnceLock::new();
        let given = Arc::new(Given { number, taken });
        seen.send_modify(|seen| seen.given.push(Arc::clone(&given)));
        Self {
            seen,
            given,
            turn: None,
        }
    }

    pub(super) fn taken_in(&mut self, turn: &TurnId) {
        self.turn = Some(turn.clone());
    }
}

impl Drop for Giving<'_> {
    fn drop(&mut self) {
        self.seen.send_modify(|seen| {
            let _ = self.given.taken.set(self.turn.is_some());
            seen.given.retain(|given| !Arc::ptr_eq(given, &self.given));
            // Its turn can have started before the answer came.
            seen.starting |= self.turn.is_some() && self.turn != seen.turn;
        });
    }
}

impl RemoteSession {
    /// Interrupt what the session does, and every message sent before this that would have
    /// reached it by now in one process.
    ///
    /// What runs is stopped at once, whatever is still on its way. Only when nothing does
    /// is this over a moment later: then those messages are all that there is to stop, and
    /// whoever called this may do next what would have let them go on.
    pub(super) async fn interrupt_as(&self, interrupt: Interrupt) -> Result<()> {
        let called = self.client.begin(interrupt, lane_of::<Interrupt>())?;
        // In a task, since the interrupt is made now, whether or not anybody waits for it.
        let rest = self.interrupt_rest(called.pushed.passed).map(tokio::spawn);
        self.answered(called).await?;
        if let Some(rest) = rest {
            // It has nothing to fail with but a host that is lost, with all that ran there.
            let _ = rest.await;
        }
        Ok(())
    }

    /// Interrupt the messages that the last interrupt went ahead of, from the one numbered
    /// `passed` on, unless none did or it found something else to stop. They would have
    /// waited behind that, and an interrupt leaves what waits alone.
    fn interrupt_rest(
        &self,
        passed: Option<u64>,
    ) -> Option<impl Future<Output = ()> + Send + use<>> {
        let mut place = Box::pin(Arc::clone(&self.turnstile).lock_owned());
        // Looked at now, so that it is behind every message that waits there and ahead of
        // the ones to come.
        let first = place.as_mut().now_or_never();
        let given = self.seen.borrow().given.clone();
        let (missed, ahead): (Vec<_>, Vec<_>) = given
            .into_iter()
            .partition(|given| passed.is_some_and(|passed| given.number >= passed));
        if (missed.is_empty() && first.is_some()) || self.runs() {
            return None;
        }
        let client = self.client.clone();
        let mut seen = self.seen.subscribe();
        Some(async move {
            let answered = |_: &Seen| ahead.iter().all(|given| given.taken.get().is_some());
            let _ = seen.wait_for(answered).await;
            if ahead.iter().any(|given| given.taken.get() == Some(&true)) {
                return;
            }
            let first = match first {
                Some(first) => first,
                None => place.await,
            };
            let called = client.begin(Interrupt::default(), Lane::Ordered);
            drop(first);
            if let Ok(called) = called {
                let _ = called.answered().await;
            }
        })
    }

    /// Whether the session works on something an interrupt stops, as far as it has told.
    fn runs(&self) -> bool {
        let fanout = &self.log.fanout;
        let command = |payload: &EventPayload| match payload {
            EventPayload::ShellStarted { .. } => Some(true),
            EventPayload::ShellFinished { .. } | EventPayload::TurnStarted { .. } => Some(false),
            _ => None,
        };
        let seen = self.seen.borrow();
        let turn = match (&seen.turn, &seen.state.activity) {
            // A turn that ran when this client joined can have started before its page.
            (None, Some(activity)) => activity.turn_started_at_ms.is_some(),
            _ => fanout.turn_ms().is_some(),
        };
        turn || seen.starting || fanout.newest(command) == Some(true)
    }
}
