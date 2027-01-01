//! What a goal and a plan of the same session have to do with each other.

use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::PlanState;
use servo_agent_plugin_sdk::{PlanGoal, PlanGoals, PlanProgress, SessionOps};

use super::{Said, Track, lock};
use crate::review::{CHECK, COST, GoalOffer, TURNS};
use crate::words;

impl Track {
    fn goals(&self) -> Option<(Arc<dyn PlanGoals>, Arc<dyn SessionOps>)> {
        // The lock is let go of before the goals are asked, since they can ask back.
        let goals = lock(&self.goals).get()?;
        Some((goals, self.ctx.session()?))
    }

    /// Whether the session has a goal that is not over.
    pub(super) fn has_goal(&self) -> bool {
        self.goals()
            .is_some_and(|(goals, session)| goals.is_open(&session))
    }

    /// What the owner can choose about a goal. `None` when there are no goals here.
    pub(super) fn goal_offer(&self) -> Option<GoalOffer> {
        let (goals, session) = self.goals()?;
        Some(GoalOffer {
            limits: goals.limits(&session),
            replaces: goals.is_open(&session),
        })
    }

    /// The goal that the owner chose, with the fields that they changed.
    pub(super) fn goal(&self, given: &[(String, String)]) -> Said<PlanGoal> {
        let (goals, session) = self.goals().ok_or("there are no goals here")?;
        let id = self.state().plan().ok_or("there is no plan")?.id;
        let mut limits = goals.limits(&session);
        let mut check = String::new();
        for (field, value) in given {
            match field.as_str() {
                CHECK => check.clone_from(value),
                COST => limits.cost = Some(value.clone()),
                TURNS => limits.turns.clone_from(value),
                _ => {}
            }
        }
        let goal = PlanGoal::new(id, words::goal(id), limits)
            .with_says(words::is_goal(id))
            .with_check(check);
        goals.check(&goal)?;
        Ok(goal)
    }

    /// Set it. Says what the model reads of it.
    pub(super) async fn set_goal(&self, goal: PlanGoal) -> Said<String> {
        let (goals, session) = self.goals().ok_or("there are no goals here")?;
        goals.set(&session, goal).await
    }

    /// Plan `id` is carried out no more.
    pub(super) fn goal_ends(&self, id: Option<u32>) {
        if let (Some(id), Some((goals, session))) = (id, self.goals()) {
            goals.plan_ended(&session, id);
        }
    }

    /// How far plan `id` is, for a goal that is about it.
    pub(crate) fn progress(&self, id: u32) -> Option<PlanProgress> {
        let state = self.state();
        let plan = state.kept.plans.iter().find(|plan| plan.id == id)?;
        let title = plan.newest().map_or("", |copy| &copy.title);
        let open = match plan.state {
            PlanState::Waiting => Some(words::GOAL_WAITS.to_owned()),
            PlanState::Planning => Some(words::GOAL_PLANS.to_owned()),
            _ => words::not_met(&plan.tasks),
        };
        Some(
            PlanProgress::new(title, plan.tasks.list())
                .with_open(open)
                .with_next(words::to_do(&plan.tasks)),
        )
    }

    /// Whether the session is in plan mode.
    pub(crate) fn holds(&self) -> bool {
        self.state().plan().is_some_and(crate::plan::Plan::holds)
    }
}

#[cfg(test)]
mod tests;
