use super::*;
use crate::goal::Stands;
use crate::testing::{World, call, wish};
use servo_agent_plugin_sdk::protocol::{FinishReason, ModelReply, Sha256Hex};
use servo_agent_plugin_sdk::{BashArgs, BashCall, BashOutput, TurnId, TurnReason};

fn output(id: &str) -> ToolAfterInput {
    let text = "31 passed".to_owned();
    let output = BashOutput::new(
        call(id),
        Some(0),
        None,
        false,
        false,
        1,
        text,
        false,
        None,
        9,
        1,
        false,
    );
    ToolAfterInput::new(output)
}

async fn runs(own: &Own, ctx: &SessionCtx, id: &str, command: &str) {
    let args = BashArgs::new(command.to_owned(), "Run the tests".to_owned(), None, None);
    let before = ToolBeforeInput::new(BashCall::new(args, call(id)));
    ToolBeforeHook::call(own, before, ctx).await.expect("runs");
    ToolAfterHook::call(own, output(id), ctx)
        .await
        .expect("ran");
}

/// A whole turn, through every hook in the order that a session calls them.
#[tokio::test]
async fn a_turn_sets_the_goal_and_leaves_evidence() {
    let world = World::new();
    let own = Own(Arc::clone(&world.hub));
    let ctx = world.ctx();
    world.track().wish(wish("all tests pass"));
    let start = TurnStartInput::new(TurnId::from("t1"), Vec::new());
    let answer = TurnStartHook::call(&own, start, &ctx)
        .await
        .expect("starts");
    assert!(matches!(answer, TurnStartAnswer::Continue));

    let outside = UserMessageInput::new("all tests pass").with_from(Some("mail".to_owned()));
    let answer = UserMessageHook::call(&own, outside, &ctx)
        .await
        .expect("read");
    assert!(matches!(
        answer,
        UserMessageAnswer::Continue { patch: None }
    ));
    let message = UserMessageInput::new("all tests pass");
    let answer = UserMessageHook::call(&own, message, &ctx)
        .await
        .expect("read");
    let UserMessageAnswer::Continue { patch: Some(patch) } = answer else {
        panic!("the model learns of the goal");
    };
    assert_eq!(patch.input, "all tests pass");
    let note = patch.note.expect("as Servo's words");
    assert!(note.contains("goal done"), "{note}");
    assert!(world.said().is_empty(), "the message comes first");

    world.track().say_what_waits();
    assert_eq!(world.said().len(), 1);
    runs(&own, &ctx, "c1", "cargo test").await;
    runs(&own, &ctx, "c2", "goal show").await;
    let goal = world.goal();
    assert_eq!(goal.evidence.ran.len(), 1);
    let ran = ("Run the tests".to_owned(), "exit code 0".to_owned());
    assert_eq!(goal.turns[0].commands, [ran]);

    let reply = ModelReply::new(
        "They pass".to_owned(),
        Vec::new(),
        FinishReason::new(FinishReason::STOP),
        Default::default(),
    );
    let response = ModelResponseInput::new(reply);
    ModelResponseHook::call(&own, response, &ctx)
        .await
        .expect("heard");
    let end = TurnEndInput::new(TurnId::from("t1"), TurnReason::Completed);
    TurnEndHook::call(&own, end, &ctx).await.expect("ends");
    assert_eq!(world.goal().turns[0].says, "They pass");
    assert_eq!(world.turns(), 1);

    // The turn that was started does not run for a goal that stopped.
    world.track().pause().expect("paused");
    let start = TurnStartInput::new(TurnId::from("own_1"), Vec::new());
    let answer = TurnStartHook::call(&own, start, &ctx).await.expect("asked");
    assert!(!matches!(answer, TurnStartAnswer::Continue));
    assert_eq!(world.goal().stands, Stands::Paused);
}

#[tokio::test]
async fn a_reload_keeps_what_is_known_and_the_end_lets_go() {
    use servo_agent_plugin_sdk::{EndReason, SessionInfo};
    let world = World::new();
    let own = Own(Arc::clone(&world.hub));
    let ctx = world.ctx();
    world.set(wish("x")).await;
    let ends = || {
        let text = String::new;
        let info = SessionInfo::new(
            ctx.session_id().clone(),
            text(),
            text(),
            text(),
            text(),
            text(),
            text(),
            Sha256Hex::new(""),
            None,
        );
        SessionEndInput::new(info, EndReason::Completed)
    };
    SessionEndHook::call(&own, ends(), &ctx)
        .await
        .expect("told");
    assert!(world.hub.known(ctx.session_id()).is_some());
    world.state().set_ending(true);
    SessionEndHook::call(&own, ends(), &ctx)
        .await
        .expect("told");
    assert!(world.hub.known(ctx.session_id()).is_none());
}
