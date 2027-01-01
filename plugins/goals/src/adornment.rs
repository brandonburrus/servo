//! How the goal stands, over the prompt field.

use std::sync::{Arc, Mutex};

use servo_agent_plugin_sdk::{
    PromptAdornment, PromptAdornmentEnv, PromptAdornmentSlot, PromptAdornmentSpan, Role, SessionId,
    SessionOps,
};

use crate::ID;
use crate::goal::Stands;
use crate::track::{Hub, lock};

pub(crate) struct Line {
    hub: Arc<Hub>,
    /// The session that is on screen.
    shown: Mutex<Option<SessionId>>,
}

impl Line {
    pub(crate) fn new(hub: Arc<Hub>) -> Self {
        Self {
            hub,
            shown: Mutex::default(),
        }
    }
}

/// The color of a state's name.
pub(crate) const fn tone(stands: Stands) -> Role {
    match stands {
        Stands::Working => Role::Accent,
        Stands::Waiting | Stands::Ended => Role::Dim,
        Stands::NeedsInput | Stands::AtLimit | Stands::Paused => Role::Warn,
        Stands::Met => Role::User,
    }
}

impl PromptAdornment for Line {
    fn id(&self) -> &str {
        "goal"
    }

    fn slot(&self) -> PromptAdornmentSlot {
        PromptAdornmentSlot::AboveRight
    }

    /// Before the agents and the jobs, which work for it.
    fn order(&self) -> i32 {
        -1
    }

    fn shown(&self, session: &dyn SessionOps) {
        *lock(&self.shown) = Some(session.id());
        // Only a session that a person started has a goal.
        if session.depth() == 0
            && let Some(ctx) = session.plugin_ctx(ID)
            && let Some(track) = self.hub.shown(&ctx)
        {
            // One that was closed with a goal says so when it is opened again.
            track.say_that_it_was_closed();
        }
    }

    fn render(&self, _env: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> {
        let id = lock(&self.shown).clone()?;
        let goal = self.hub.known(&id)?.stands()?;
        Some(vec![
            PromptAdornmentSpan::new("Goal: ", Role::Dim),
            PromptAdornmentSpan::new(goal.name(), tone(goal)),
        ])
    }
}

#[cfg(test)]
mod tests;
