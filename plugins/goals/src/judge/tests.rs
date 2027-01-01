use super::*;
use crate::testing::{World, wish};
use servo_agent_plugin_sdk::{Error, SummarizerReply};

fn goal(check: Option<&str>) -> Goal {
    let mut wish = wish("all tests pass");
    wish.check = check.map(str::to_owned);
    let mut goal = Goal::new(wish, 0);
    goal.evidence
        .add("cargo test", "exit code 0".to_owned(), "31 passed");
    goal
}

#[test]
fn a_verdict_is_read_with_or_without_a_fence() {
    let met = "```json\n{\"met\": true, \"reason\": \"31 tests\\npassed\"}\n```";
    assert_eq!(read(met), Some(Verdict::Met("31 tests passed".to_owned())));
    let not = "{\"met\": false, \"reason\": \"One fails\"}";
    assert_eq!(
        read(not),
        Some(Verdict::NotMet("One fails".to_owned(), None))
    );
    for unclear in [
        "",
        "It is met",
        "}{",
        "{\"met\": true}",
        "{\"met\": \"true\", \"reason\": \"x\"}",
        "{\"met\": true, \"reason\": \" \"}",
        "{\"met\": true, \"reason\": \"x\"} {\"met\": false, \"reason\": \"y\"}",
    ] {
        assert_eq!(read(unclear), None, "{unclear}");
    }
}

/// While the owner's check fails nobody has to be asked, and it costs nothing.
#[tokio::test]
async fn the_check_comes_first() {
    let world = World::new();
    let goal = goal(Some("echo 2 failed; exit 1"));
    let (verdict, checked) = look(&world.ctx(), &goal, "done", None).await;
    let why = "echo 2 failed; exit 1 ended with 1".to_owned();
    assert_eq!(verdict, Verdict::NotMet(why, Some("2 failed".to_owned())));
    assert_eq!(checked, Some(false));
    assert!(world.session.judged.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_second_model_sees_what_was_said_and_what_was_run() {
    let world = World::new();
    world.judges("{\"met\": true, \"reason\": \"cargo test passed\"}");
    let (verdict, checked) = look(&world.ctx(), &goal(Some("true")), "It works", None).await;
    assert_eq!(verdict, Verdict::Met("cargo test passed".to_owned()));
    assert_eq!(checked, Some(true));
    let asked = world.session.judged.lock().unwrap().remove(0);
    let said: Value = serde_json::from_str(&asked.input).expect("one object");
    assert_eq!(said["goal"], "all tests pass");
    assert_eq!(said["claim"], "It works");
    assert_eq!(said["check"]["command"], "true");
    assert_eq!(said["commands"][0]["output_end"], "31 passed");
    assert_eq!(asked.purpose, "goal");
}

/// Only a clear yes is one.
#[tokio::test]
async fn no_clear_answer_is_no_yes() {
    let world = World::new();
    world.judges("Looks good to me");
    let (verdict, checked) = look(&world.ctx(), &goal(None), "x", None).await;
    assert!(matches!(&verdict, Verdict::NotMet(why, None) if why.contains("no clear answer")));
    assert_eq!(checked, None);
    let cut = "{\"met\": true, \"reason\": \"x\"}";
    let cut = SummarizerReply::new(cut, ReplyEnd::Truncated, Default::default());
    world.session.verdicts.lock().unwrap().push_back(Ok(cut));
    let (verdict, _) = look(&world.ctx(), &goal(None), "x", None).await;
    assert!(matches!(&verdict, Verdict::NotMet(why, None) if why.contains("did not finish")));
    let failed = Err(Error::Other("no key".to_owned()));
    world.session.verdicts.lock().unwrap().push_back(failed);
    let (verdict, _) = look(&world.ctx(), &goal(None), "x", None).await;
    assert!(matches!(&verdict, Verdict::Unknown(why) if why.contains("no key")));
}
