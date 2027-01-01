//! What the plugins for goals and for plans need of each other, so that a plan can be carried
//! out as a goal. See `spec/tech/plans.md`.

use std::sync::Arc;

use async_trait::async_trait;

use crate::protocol::SessionId;
use crate::session::SessionOps;

/// Has a plan be the goal of its session.
#[async_trait]
pub trait PlanGoals: Send + Sync + 'static {
    /// How far such a goal goes when the owner says nothing else.
    fn limits(&self, session: &Arc<dyn SessionOps>) -> GoalLimits;

    /// Whether the session has a goal that is not over.
    fn is_open(&self, session: &Arc<dyn SessionOps>) -> bool;

    /// Why `goal` can't be set, for the owner who filled it in.
    fn check(&self, goal: &PlanGoal) -> Result<(), String>;

    /// Set `goal`, for which the owner has to have asked just now. One that is open is replaced.
    /// Says what the model reads of it.
    async fn set(&self, session: &Arc<dyn SessionOps>, goal: PlanGoal) -> Result<String, String>;

    /// Plan `id` is carried out no more, so a goal that is about it ends.
    fn plan_ended(&self, session: &Arc<dyn SessionOps>, id: u32);
}

/// Knows how the plan stands that a goal is about.
pub trait GoalPlans: Send + Sync + 'static {
    /// Whether the session is in plan mode, so that a goal has to wait for the owner.
    fn waits(&self, session: &SessionId) -> bool;

    /// How far plan `id` is. `None` when the session has none.
    fn progress(&self, session: &SessionId, id: u32) -> Option<PlanProgress>;
}

crate::service::services!(
    dyn PlanGoals => "what sets a goal for a plan",
    dyn GoalPlans => "what knows how plans stand",
);

/// How far a goal goes before Servo asks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct GoalLimits {
    /// In dollars, as it is typed: `5.00`. `None` when what the model costs is not known.
    pub cost: Option<String>,
    pub turns: String,
}

impl GoalLimits {
    #[must_use]
    pub fn new(cost: Option<String>, turns: impl Into<String>) -> Self {
        Self {
            cost,
            turns: turns.into(),
        }
    }
}

/// A plan that is to be a goal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PlanGoal {
    /// The number of the plan.
    pub id: u32,
    /// What has to be true at the end. It counts as the owner's words, so none of the model's
    /// are in it.
    pub text: String,
    /// What the model reads of the goal, before how it can end it.
    pub says: String,
    /// A command that has to succeed. Empty without one.
    pub check: String,
    /// As it was typed.
    pub limits: GoalLimits,
}

impl PlanGoal {
    #[must_use]
    pub fn new(id: u32, text: impl Into<String>, limits: GoalLimits) -> Self {
        Self {
            id,
            text: text.into(),
            limits,
            ..Self::default()
        }
    }

    with_fields!(with_says => says: String, with_check => check: String);
}

/// How far a plan is, by its tasks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PlanProgress {
    pub title: String,
    /// All tasks with how they stand, and the reasons that the model gave.
    pub tasks: String,
    /// Why it is not carried out yet, for the model. `None` when nothing is left.
    pub open: Option<String>,
    /// What comes next, for the model.
    pub next: Option<String>,
}

impl PlanProgress {
    #[must_use]
    pub fn new(title: impl Into<String>, tasks: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            tasks: tasks.into(),
            ..Self::default()
        }
    }

    with_fields!(with_open => open: Option<String>, with_next => next: Option<String>);
}
