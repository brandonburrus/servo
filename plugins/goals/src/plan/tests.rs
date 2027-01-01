use std::sync::Mutex;

use servo_agent_plugin_sdk::{GoalPlans, PlanProgress, ServiceHandle, SessionId};

use super::*;
use crate::goal::Stands;
use crate::settings::Limits;
use crate::testing::{World, wish};

/// The plans of a session, as a test has them stand.
#[derive(Default)]
struct Plans {
    waits: Mutex<bool>,
    open: Mutex<Option<String>>,
}

impl GoalPlans for Plans {
    fn waits(&self, _: &SessionId) -> bool {
        *self.waits.lock().unwrap()
    }

    fn progress(&self, _: &SessionId, id: u32) -> Option<PlanProgress> {
        let open = self.open.lock().unwrap().clone();
        let next = open.as_ref().map(|_| "Next: 2. Read it".to_owned());
        let plan = PlanProgress::new("Keep sessions", "1. Add it (done)");
        (id == 1).then(|| plan.with_open(open).with_next(next))
    }
}

fn planned() -> (World, Arc<Plans>) {
    let world = World::new();
    let plans = Arc::new(Plans::default());
    let handle = ServiceHandle::of(Arc::clone(&plans) as Arc<dyn GoalPlans>);
    world.hub.set_up(Limits::default(), None, handle);
    (world, plans)
}

fn asked(check: &str) -> PlanGoal {
    let limits = GoalLimits::new(Some("$2".to_owned()), "7");
    PlanGoal::new(1, "Carry out plan 1", limits)
        .with_says("The plan is your goal.".to_owned())
        .with_check(check.to_owned())
}

async fn set(world: &World) -> String {
    let session: Arc<dyn SessionOps> = world.session.clone();
    let goals = ForPlans(Arc::clone(&world.hub));
    goals.set(&session, asked("")).await.expect("a goal")
}

#[tokio::test]
async fn a_plan_is_the_goal_with_what_the_owner_filled_in() {
    let (world, _) = planned();
    let session: Arc<dyn SessionOps> = world.session.clone();
    let goals = ForPlans(Arc::clone(&world.hub));
    // What the model costs is not known.
    assert_eq!(goals.limits(&session), GoalLimits::new(None, "50"));
    assert!(!goals.is_open(&session));
    let says = goals.set(&session, asked(" cargo test ")).await.unwrap();
    assert!(
        says.starts_with("The plan is your goal.\n- When all"),
        "{says}"
    );
    assert!(says.contains("`cargo test`"), "{says}");
    assert!(goals.is_open(&session));
    let goal = world.goal();
    assert_eq!((goal.most_cost, goal.most_turns), (2_000_000, 7));
    assert_eq!((goal.plan, goal.stands), (Some(1), Stands::Working));
    // The owner's messages say nothing of it.
    world.track().say_what_waits();
    assert!(world.stood().is_empty());
    assert_eq!(world.said().len(), 1);
}

#[test]
fn what_is_no_limit_is_refused() {
    let goals = ForPlans(Arc::default());
    let with = |cost: &str, turns: &str| {
        let limits = GoalLimits::new(Some(cost.to_owned()), turns);
        goals.check(&PlanGoal::new(1, "x", limits))
    };
    assert_eq!(with("5.00", "50"), Ok(()));
    assert!(with("0", "50").unwrap_err().contains("cost"));
    assert!(with("5", "many").unwrap_err().contains("turns"));
}

/// Then no model is asked, which would cost something.
#[tokio::test]
async fn it_is_not_met_while_a_task_is_left() {
    let (world, plans) = planned();
    set(&world).await;
    *plans.open.lock().unwrap() = Some("Not met. 1 task is open".to_owned());
    let refused = world.track().done("all done").await;
    assert_eq!(refused, Err("Not met. 1 task is open".to_owned()));
    assert!(world.session.judged.lock().unwrap().is_empty());

    *plans.open.lock().unwrap() = None;
    world.judges("{\"met\": true, \"reason\": \"it is done\"}");
    world.track().done("all done").await.expect("it is met");
    let asked = world.session.judged.lock().unwrap().remove(0);
    assert!(asked.input.contains("1. Add it (done)"), "{}", asked.input);
    assert!(asked.instructions.contains("`plan`: the plan"));
}

#[tokio::test]
async fn the_next_turn_names_the_next_task() {
    let (world, plans) = planned();
    let track = world.track();
    track.turn_started(&"turn_1".into());
    set(&world).await;
    *plans.open.lock().unwrap() = Some("Not met".to_owned());
    world.ends("turn_1", true).await;
    let turns = world.session.turns.lock().unwrap();
    let text = &turns[0].text;
    assert!(text.contains("Next: 2. Read it\nGo on with it."), "{text}");
}

/// Also one that has nothing to do with a plan, since the owner can turn plan mode on under it.
#[tokio::test]
async fn a_goal_waits_in_plan_mode() {
    let (world, plans) = planned();
    let track = world.set(wish("all tests pass")).await;
    *plans.waits.lock().unwrap() = true;
    world.ends("turn_1", true).await;
    assert_eq!(world.turns(), 0);
    assert_eq!(track.stands(), Some(Stands::Waiting));
}

#[tokio::test]
async fn it_ends_with_its_plan_and_no_other_goal_does() {
    let (world, _) = planned();
    let session: Arc<dyn SessionOps> = world.session.clone();
    let goals = ForPlans(Arc::clone(&world.hub));
    set(&world).await;
    goals.plan_ended(&session, 2);
    assert!(goals.is_open(&session));
    goals.plan_ended(&session, 1);
    assert_eq!(world.goal().stands, Stands::Ended);
    world.set(wish("all tests pass")).await;
    goals.plan_ended(&session, 1);
    assert!(goals.is_open(&session));
}

/// The owner made another goal of it.
#[tokio::test]
async fn with_other_words_it_is_no_plans_any_more() {
    let (world, _) = planned();
    set(&world).await;
    let track = world.track();
    let mut wish = crate::form::of(&world.goal());
    wish.most_turns = 9;
    track.change(wish.clone()).unwrap();
    assert_eq!(world.goal().plan, Some(1));
    wish.text = "The first task is done".to_owned();
    track.change(wish).unwrap();
    assert_eq!(world.goal().plan, None);
}
