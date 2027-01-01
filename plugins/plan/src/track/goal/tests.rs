use std::sync::Mutex;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{GoalLimits, GoalPlans, PlanGoals, ServiceHandle, TurnReason};

use super::*;
use crate::goal::ForGoals;
use crate::review::Offers;
use crate::settings::ModelStarts;
use crate::testing::{Owner, World};

/// The goals of a session, which only write down what is asked of them.
#[derive(Default)]
struct Goals {
    set: Mutex<Vec<PlanGoal>>,
    ended: Mutex<Vec<u32>>,
    open: Mutex<bool>,
}

#[async_trait]
impl PlanGoals for Goals {
    fn limits(&self, _: &Arc<dyn SessionOps>) -> GoalLimits {
        GoalLimits::new(Some("5.00".to_owned()), "50")
    }

    fn is_open(&self, _: &Arc<dyn SessionOps>) -> bool {
        *self.open.lock().unwrap()
    }

    fn check(&self, goal: &PlanGoal) -> Result<(), String> {
        match goal.limits.turns.as_str() {
            "none" => Err("The number of turns has to be a number above 0".to_owned()),
            _ => Ok(()),
        }
    }

    async fn set(&self, _: &Arc<dyn SessionOps>, goal: PlanGoal) -> Result<String, String> {
        *self.open.lock().unwrap() = true;
        let says = format!("{}\n- When all of it is true", goal.says);
        self.set.lock().unwrap().push(goal);
        Ok(says)
    }

    fn plan_ended(&self, _: &Arc<dyn SessionOps>, id: u32) {
        self.ended.lock().unwrap().push(id);
    }
}

fn world() -> (World, Arc<Goals>) {
    let world = World::new();
    let goals = Arc::new(Goals::default());
    let handle = ServiceHandle::of(Arc::clone(&goals) as Arc<dyn PlanGoals>);
    world.hub.set_up(ModelStarts::Allow, handle);
    (world, goals)
}

/// A plan with two tasks that is the goal.
async fn planned() -> (World, Arc<Goals>) {
    let (world, goals) = world();
    world.starts().await;
    let does = Owner::Fills("goal", &[("check", "cargo test"), ("turns", "9")]);
    world.proposes(&["Add it", "Read it"], "", does).await;
    (world, goals)
}

fn progress(world: &World) -> PlanProgress {
    let goals = ForGoals(Arc::clone(&world.hub));
    goals.progress(&"ses_1".into(), 1).expect("a plan")
}

#[tokio::test]
async fn an_approved_plan_can_be_the_goal() {
    let (world, goals) = planned().await;
    let set = goals.set.lock().unwrap().remove(0);
    assert_eq!(set.text, "Carry out plan 1 until every task is done");
    assert_eq!(set.check, "cargo test");
    assert_eq!(set.limits, GoalLimits::new(Some("5.00".to_owned()), "9"));
    assert_eq!(world.answered()[0].answer, "goal");
    let told = world.only_told();
    assert!(
        told.text.starts_with("The user approved your plan."),
        "{}",
        told.text
    );
    let end = "So change it.\n\nThe plan is also your goal: carry out plan 1 until every task is \
               done.\nA task that you drop needs a reason that the user would accept. One that \
               failed keeps the goal open: try another way, propose a changed plan, drop it with \
               a reason, or ask with `goal blocked`.\n- When all of it is true";
    assert!(told.text.ends_with(end), "{}", told.text);
}

/// Nothing is approved by an answer that can't be carried out.
#[tokio::test]
async fn with_a_limit_that_is_none_the_plan_still_waits() {
    let (world, goals) = world();
    world.starts().await;
    let does = Owner::Fills("goal", &[("turns", "none")]);
    world.proposes(&["Add it"], "", does).await;
    assert_eq!(world.facts().state, PlanState::Waiting);
    assert!(world.is_held() && world.told().is_empty());
    assert!(goals.set.lock().unwrap().is_empty());
    let warned = world.warned.lock().unwrap().clone();
    assert!(warned[0].contains("number of turns"), "{warned:?}");
}

#[tokio::test]
async fn it_is_not_met_until_each_task_is_done_or_dropped() {
    let (world, _) = planned().await;
    let track = world.track();
    let mark = |number: &str, state, why| {
        let numbers = [number.to_owned()];
        let track = Arc::clone(&track);
        async move { track.mark(&numbers, state, why).await.unwrap() }
    };
    use servo_agent_plugin_sdk::protocol::TaskState::{Done, Dropped, Failed};
    let now = progress(&world);
    assert_eq!(now.next.as_deref(), Some("Next: 1. Add it"));
    let open = now.open.unwrap();
    assert!(
        open.starts_with("Not met. 2 tasks are open: 1. Add it, 2. Read it.\nDo them"),
        "{open}"
    );
    mark("2", Failed, Some("no disk")).await;
    assert_eq!(
        progress(&world).open.unwrap(),
        "Not met. 1 task is open: 1. Add it. 1 failed: 2. Read it.\nDo them, propose a changed \
         plan, or drop one with a reason."
    );
    mark("1", Done, None).await;
    let now = progress(&world);
    assert!(now.open.unwrap().starts_with("Not met. 1 task failed: 2."));
    assert_eq!(now.next.as_deref(), Some("Failed: 2. Read it"));
    mark("2", Dropped, Some("not needed")).await;
    let now = progress(&world);
    assert_eq!((now.open, now.next), (None, None));
    assert!(now.tasks.contains("(dropped: not needed)"), "{}", now.tasks);
    assert_eq!(now.title, "Keep sessions");
}

/// A plan whose last task failed is over, and the goal is not.
#[tokio::test]
async fn a_changed_plan_can_be_proposed_after_the_last_task_failed() {
    let (world, _) = planned().await;
    world.told();
    let numbers = ["1".to_owned(), "2".to_owned()];
    let failed = servo_agent_plugin_sdk::protocol::TaskState::Failed;
    let track = world.track();
    track.mark(&numbers, failed, Some("no")).await.unwrap();
    assert!(track.facts().is_none());
    world.writes(1, "plan.md", crate::testing::plan(&["Another way"]));
    let goals = ForGoals(Arc::clone(&world.hub));
    assert!(!goals.waits(&"ses_1".into()));
    track.propose("it did not work").await.unwrap();
    assert!(goals.waits(&"ses_1".into()));
    let open = progress(&world).open.unwrap();
    assert!(open.contains("waits for the user"), "{open}");
}

#[tokio::test]
async fn the_goal_ends_with_the_plan() {
    let (world, goals) = planned().await;
    world.track().cancel().await.unwrap();
    assert_eq!(*goals.ended.lock().unwrap(), [1]);
}

#[tokio::test]
async fn the_goal_ends_when_the_owner_lets_the_model_leave() {
    let (world, goals) = planned().await;
    world.owner(Owner::Chooses("Leave plan mode"));
    world.track().leave("it was done by hand").await.unwrap();
    world.settles().await;
    assert!(world.track().facts().is_none());
    assert_eq!(*goals.ended.lock().unwrap(), [1]);
}

/// The goal has the model go on, and has a reminder of its own.
#[tokio::test]
async fn under_a_goal_the_plan_reminds_of_nothing_and_none_is_started() {
    let (world, goals) = planned().await;
    world.told();
    world.takes_a_turn(TurnReason::Completed);
    assert!(world.told().is_empty());
    let track = world.track();
    track.requested(3).await;
    assert_eq!(world.hears(), None);
    for _ in 0..20 {
        track.requested(3).await;
    }
    assert!(world.told().is_empty());
    *goals.open.lock().unwrap() = false;
    assert!(world.hears().is_some());

    let (world, goals) = self::world();
    *goals.open.lock().unwrap() = true;
    let refused = world.track().start_for_model(ModelStarts::Allow, "x").await;
    assert_eq!(refused, Err(words::HAS_GOAL.to_owned()));
    // The owner can.
    world.track().start_for_owner(true).await.unwrap();
}

#[test]
fn the_owner_reads_what_it_will_do() {
    let offer = GoalOffer {
        limits: GoalLimits::new(Some("5.00".to_owned()), "50"),
        replaces: false,
    };
    let offers = |offer: GoalOffer| Offers {
        goal: Some(offer),
        hand: None,
    };
    let answers = crate::review::answers(false, true, &offers(offer.clone()));
    let labels: Vec<_> = answers.iter().map(|answer| answer.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "Approve",
            "Approve and run as a goal",
            "Send back with notes",
            "Cancel the plan"
        ]
    );
    let says = "Servo goes on until every task is done, for at most $5.00 and 50 turns.";
    assert_eq!(answers[1].words(true, &[]).1, says);
    let given = [("check".to_owned(), "make".to_owned())];
    assert!(
        answers[1]
            .words(false, &given)
            .1
            .ends_with("50 turns, and until your check passes.")
    );
    // One that was carried out for a while goes on as it did.
    assert_eq!(
        crate::review::answers(true, true, &offers(offer.clone())).len(),
        3
    );
    let offer = GoalOffer {
        limits: GoalLimits::new(None, "50"),
        replaces: true,
    };
    let answers = crate::review::answers(false, true, &offers(offer.clone()));
    assert!(
        answers[1]
            .says
            .ends_with("This replaces the goal that is open.")
    );
    assert_eq!(answers[1].more.as_ref().unwrap().fields.len(), 2);
}
