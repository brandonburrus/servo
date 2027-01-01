//! Where a run's events go until there is a writer to draw them.
//!
//! The writer is styled from the config the session was opened with, so it cannot
//! exist before the session does, and a session has events while it is built.

use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_core::EventSink;
use servo_agent_plugin_sdk::Event;

/// Events held in order until a writer is installed, and handed on from then.
#[derive(Default)]
pub(crate) struct RelaySink {
    state: Mutex<State>,
}

enum State {
    Held(Vec<Event>),
    Forwarding(Arc<dyn EventSink>),
}

impl Default for State {
    fn default() -> Self {
        Self::Held(Vec::new())
    }
}

impl RelaySink {
    /// Draw what was held, and everything after it, through `writer`.
    pub(crate) fn install(&self, writer: Arc<dyn EventSink>) {
        // Held for the whole drain, so an event arriving now cannot overtake one
        // held from before it.
        let mut state = self.state();
        if let State::Held(held) = std::mem::replace(&mut *state, State::Forwarding(writer.clone()))
        {
            for event in held {
                // A writer is a viewer: the log has the event whatever it says.
                let _ = writer.write(event);
            }
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl EventSink for RelaySink {
    fn write(&self, event: Event) -> io::Result<()> {
        match &mut *self.state() {
            State::Held(held) => {
                held.push(event);
                Ok(())
            }
            State::Forwarding(writer) => writer.write(event),
        }
    }
}

#[cfg(test)]
mod tests;
