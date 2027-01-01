//! What a goal asks of the plan that it is about.

use std::sync::Arc;

use servo_agent_plugin_sdk::{GoalPlans, PlanProgress, SessionId};

use crate::track::Hub;

pub(crate) struct ForGoals(pub(crate) Arc<Hub>);

impl GoalPlans for ForGoals {
    fn waits(&self, session: &SessionId) -> bool {
        self.0.known(session).is_some_and(|track| track.holds())
    }

    fn progress(&self, session: &SessionId, id: u32) -> Option<PlanProgress> {
        self.0.known(session)?.progress(id)
    }
}
