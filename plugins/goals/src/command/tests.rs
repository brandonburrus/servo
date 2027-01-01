use super::*;
use crate::testing::{World, wish};
use servo_agent_plugin_sdk::SessionOps;

fn words(line: &[&str]) -> Vec<String> {
    line.iter().map(|word| (*word).to_owned()).collect()
}

/// Run the command as the model does: its exit code, and what it said.
async fn run_it(world: &World, argv: &[&str]) -> (i32, String) {
    let command = GoalCommand(Arc::clone(&world.hub));
    let (out, err) = (world.temp.path().join("out"), world.temp.path().join("err"));
    let open = async |path| tokio::fs::File::create(path).await.expect("a file");
    let io = CommandIo::new(open(&out).await, open(&err).await);
    let session = world.session.clone() as Arc<dyn SessionOps>;
    let invocation = Invocation::new(words(argv), world.project()).with_session(session);
    let code = command.invoke(invocation, io).await.expect("it runs");
    // A file that is dropped may still be writing.
    for _ in 0..200 {
        let from = if code == 0 { &out } else { &err };
        let said = std::fs::read_to_string(from).expect("text");
        if !said.is_empty() {
            return (code, said);
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("it said nothing");
}

#[test]
fn what_cannot_be_read_is_refused() {
    for (argv, why) in [
        (vec![], "expected a subcommand"),
        (vec!["show", "x"], "show takes nothing"),
        (vec!["done", " "], "done needs how you know"),
        (vec!["blocked"], "blocked needs a question"),
        (vec!["set", "x"], "there is no set"),
    ] {
        assert_eq!(parse(&words(&argv)), Err(why.to_owned()));
    }
    let done = Request::Done("It works".to_owned());
    assert_eq!(parse(&words(&["done", "It", "works"])), Ok(done));
}

#[tokio::test]
async fn it_is_not_listed_and_only_the_owners_session_has_it() {
    let world = World::new();
    let command = GoalCommand(Arc::clone(&world.hub));
    assert!(command.requires_owner());
    assert!(command.spec().unlisted);
    assert_eq!(command.effect(&[]).await, CommandEffect::Session);
    let (code, said) = run_it(&world, &["show"]).await;
    assert_eq!((code, &*said), (1, "goal: this session has no goal\n"));
    let (code, said) = run_it(&world, &["met"]).await;
    assert_eq!(code, 2);
    assert!(said.contains("usage: goal show"), "{said}");
}

#[tokio::test]
async fn the_model_reads_how_the_goal_stands() {
    let world = World::new();
    let mut wanted = wish("all tests pass");
    wanted.check = Some("cargo test".to_owned());
    world.set(wanted).await;
    let (code, said) = run_it(&world, &["show"]).await;
    assert_eq!(code, 0);
    for part in [
        "all tests pass\n\nState: Working\n",
        "The user's check: cargo test (not run yet)",
        "Spent: $0.00 of $5.00",
        "Turns that Servo started: 0 of 50",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
}

#[tokio::test]
async fn a_claim_and_a_question_come_back_to_the_model() {
    let world = World::new();
    world.set(wish("x")).await;
    world.judges("{\"met\": false, \"reason\": \"sk-secret is in it\"}");
    let (code, said) = run_it(&world, &["done", "It", "is"]).await;
    assert_eq!(code, 1);
    assert!(said.contains("not met yet: [redacted] is in it"), "{said}");
    let (code, _) = run_it(&world, &["blocked", "Which?"]).await;
    assert_eq!(code, 0);
}
