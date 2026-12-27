//! A place in a session that a search found, which is gone to once the session is open.

use std::sync::{Arc, Mutex, PoisonError};

use servo_agent_sdk::{HelpEntry, SessionId};

use crate::app::App;
use crate::words::Words;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    /// The session of the agent that it is in, unless it is in the session itself.
    pub(crate) agent: Option<SessionId>,
    /// The number of its event.
    pub(crate) seq: u64,
    pub(crate) words: Words,
}

impl Place {
    /// Go there in `app`, which shows the session.
    pub(crate) fn go(self, app: &mut App, starts: Vec<HelpEntry>) {
        match self.agent {
            None => app.aim_at(self.seq, self.words),
            Some(agent) => {
                let screen = crate::agents::Screen::at(app, starts, agent, self.seq, self.words);
                app.agents = Some(screen);
            }
        }
    }
}

/// The place to go to in the session that is being opened.
#[derive(Clone, Default)]
pub(crate) struct Places(Arc<Mutex<Option<(SessionId, Place)>>>);

impl Places {
    /// Open the session `id` at `place`, or as any other.
    pub(crate) fn set(&self, id: &SessionId, place: Option<Place>) {
        let place = place.map(|place| (id.clone(), place));
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = place;
    }

    /// Where the session `id`, which is open now, is to be shown.
    pub(crate) fn take(&self, id: &SessionId) -> Option<Place> {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (of, place) = held.take()?;
        (of == *id).then_some(place)
    }
}
