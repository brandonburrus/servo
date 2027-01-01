//! A plan as the goal of its session, which the owner chooses when they approve it.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{GoalLimits, PlanGoal, PlanGoals, SessionOps};

use crate::ID;
use crate::form;
use crate::goal::Wish;
use crate::settings::micros;
use crate::track::{Hub, Track};

pub(crate) struct ForPlans(pub(crate) Arc<Hub>);

impl ForPlans {
    fn track(&self, session: &Arc<dyn SessionOps>) -> Option<Arc<Track>> {
        self.0.shown(&session.plugin_ctx(ID)?)
    }

    /// The goal as it was filled in.
    fn wish(&self, goal: &PlanGoal) -> Result<Wish, String> {
        let above = |what: &str| format!("{what} has to be a number above 0");
        let most_cost = match &goal.limits.cost {
            Some(cost) => form::dollars(cost).ok_or_else(|| above("The cost"))?,
            None => micros(self.0.limits().cost).unwrap_or(1),
        };
        let turns = form::turns(&goal.limits.turns);
        let check = goal.check.trim();
        Ok(Wish {
            text: goal.text.clone(),
            check: (!check.is_empty()).then(|| check.to_owned()),
            most_cost,
            most_turns: turns.ok_or_else(|| above("The number of turns"))?,
        })
    }
}

#[async_trait]
impl PlanGoals for ForPlans {
    fn limits(&self, session: &Arc<dyn SessionOps>) -> GoalLimits {
        let limits = self.0.limits();
        let cost = form::amount(micros(limits.cost).unwrap_or(1));
        let cost = cost.trim_start_matches('$').to_owned();
        let priced = self.0.has_price(&session.model());
        GoalLimits::new(priced.then_some(cost), limits.turns.to_string())
    }

    fn is_open(&self, session: &Arc<dyn SessionOps>) -> bool {
        self.track(session)
            .is_some_and(|track| track.stands().is_some())
    }

    fn check(&self, goal: &PlanGoal) -> Result<(), String> {
        self.wish(goal).map(drop)
    }

    async fn set(&self, session: &Arc<dyn SessionOps>, goal: PlanGoal) -> Result<String, String> {
        let wish = self.wish(&goal)?;
        if !session.hooks_active(ID) {
            return Err("goals are off in this session after an error".to_owned());
        }
        let track = self.track(session).ok_or("the session is over")?;
        Ok(track.set_for_plan(wish, goal.id, &goal.says).await)
    }

    fn plan_ended(&self, session: &Arc<dyn SessionOps>, id: u32) {
        if let Some(track) = self.track(session) {
            track.plan_ended(id);
        }
    }
}

#[cfg(test)]
mod tests;
