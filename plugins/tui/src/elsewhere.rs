//! What the sessions that no terminal shows have to tell their owner, who may be looking
//! at this one instead.

use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use servo_agent_plugin_sdk::{SessionControl, SessionId, SessionWaits};
use tokio::time::Instant;

/// How often the host is asked. It reads files for its answer.
const EVERY: Duration = Duration::from_secs(5);

/// Asks the host for that, beside the loop and one question at a time.
#[derive(Default)]
pub(crate) struct Elsewhere {
    asked: Option<Instant>,
    waiting: Option<BoxFuture<'static, Told>>,
}

/// What the host said.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Told {
    /// A line for each thing that happened.
    pub(crate) lines: Vec<String>,
    /// How many of them wait for the person now.
    pub(crate) waiting: usize,
    /// Who waits for whom around the session on screen.
    pub(crate) waits: SessionWaits,
    pub(crate) shown: Option<SessionId>,
    /// Whether that session is to go on in another version of Servo.
    pub(crate) moves_on: bool,
}

impl Elsewhere {
    /// Ask `host` about the others and the session that is `shown`, once it is time to and no answer is on its way.
    pub(crate) fn follow(&mut self, host: Option<&Arc<dyn SessionControl>>, shown: SessionId) {
        let early = self.asked.is_some_and(|asked| asked.elapsed() < EVERY);
        if early || self.waiting.is_some() {
            return;
        }
        if let Some(host) = host.cloned() {
            self.asked = Some(Instant::now());
            self.waiting = Some(Box::pin(async move {
                Told {
                    lines: host.news().await,
                    waiting: host.waiting().await,
                    waits: host.waits(&shown).await,
                    moves_on: host.moves_on(&shown).await,
                    shown: Some(shown),
                }
            }));
        }
    }

    /// Whether an answer is on its way.
    pub(crate) fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    /// The next answer. With no question out this never resolves.
    pub(crate) async fn landed(&mut self) -> Told {
        let Some(waiting) = self.waiting.as_mut() else {
            return std::future::pending().await;
        };
        // Held in `self` while it is polled, so a `select` that drops this call
        // for another arm leaves the question where it was.
        let told = waiting.await;
        self.waiting = None;
        told
    }
}

#[cfg(test)]
mod tests;
