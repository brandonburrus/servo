//! How the plan stands, over the prompt field.

use std::sync::{Arc, Mutex};

use servo_agent_plugin_sdk::protocol::PlanState;
use servo_agent_plugin_sdk::{
    PromptAdornment, PromptAdornmentEnv, PromptAdornmentSlot, PromptAdornmentSpan, Role, SessionId,
    SessionOps, Waiting,
};

use crate::ID;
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

impl PromptAdornment for Line {
    fn id(&self) -> &str {
        "plan"
    }

    fn slot(&self) -> PromptAdornmentSlot {
        PromptAdornmentSlot::AboveRight
    }

    /// Before the goal, which can be to carry it out.
    fn order(&self) -> i32 {
        -2
    }

    fn shown(&self, session: &dyn SessionOps) {
        *lock(&self.shown) = Some(session.id());
        // Only a session that a person started has a plan.
        if session.depth() == 0
            && let Some(ctx) = session.plugin_ctx(ID)
            && let Some(track) = self.hub.shown(&ctx)
        {
            track.tell_what_is_owed();
        }
    }

    fn render(&self, _env: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> {
        let id = lock(&self.shown).clone()?;
        let plan = self.hub.known(&id)?.facts()?;
        let mut spans = vec![PromptAdornmentSpan::new("Plan: ", Role::Dim)];
        match plan.state {
            PlanState::Waiting => spans.push(PromptAdornmentSpan::new("Needs you", Role::Warn)),
            PlanState::Working => {
                let done = format!("{} of {}", plan.done, plan.total);
                spans.push(PromptAdornmentSpan::new(done, Role::Accent));
                if plan.failed > 0 {
                    spans.push(PromptAdornmentSpan::new(", ", Role::Dim));
                    let failed = format!("{} failed", plan.failed);
                    spans.push(PromptAdornmentSpan::new(failed, Role::Alert));
                }
            }
            _ => spans = vec![PromptAdornmentSpan::new("Planning", Role::Accent)],
        }
        Some(spans)
    }

    fn waits(&self) -> Option<Waiting> {
        let id = lock(&self.shown).clone()?;
        let plan = self.hub.known(&id)?.facts()?;
        let waits = plan.state == PlanState::Waiting;
        waits.then(|| Waiting::new("A plan waits for your answer", "Review", "/plan"))
    }
}

#[cfg(test)]
mod tests;
