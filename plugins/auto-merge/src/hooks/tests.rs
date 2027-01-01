use super::*;
use crate::settings::Settings;
use crate::testing::World;
use servo_agent_plugin_sdk::{
    BashOutput, CallId, EndReason, SessionId, SessionInfo, Sha256Hex, TurnId, TurnReason,
};

fn output() -> ToolAfterInput {
    ToolAfterInput::new(BashOutput::new(
        CallId::from("call_1"),
        Some(0),
        None,
        false,
        false,
        1,
        String::new(),
        false,
        None,
        0,
        0,
        false,
    ))
}

#[tokio::test]
async fn a_session_and_its_agents_say_which_branches_they_work_on() {
    let world = World::new();
    let own = Own {
        hub: Arc::clone(&world.hub),
        around: world.around.clone(),
    };
    let below = Below(Arc::clone(&world.hub));
    let ctx = world.ctx();
    // Before the session is known there is nothing to tell.
    ToolAfterHook::call(&below, output(), &ctx)
        .await
        .expect("fine");
    assert!(world.hub.known().is_none());
    let turn = TurnId::from("turn_1");
    TurnStartHook::call(&own, TurnStartInput::new(turn.clone(), Vec::new()), &ctx)
        .await
        .expect("fine");
    let track = world.hub.known().expect("it is known");
    assert_eq!(track.state().turn, Some(turn.clone()));
    world.commit("retry", "b.txt", "two\n", "Two");
    ToolAfterHook::call(&own, output(), &ctx)
        .await
        .expect("fine");
    world.commit("other", "c.txt", "three\n", "Three");
    ToolAfterHook::call(&below, output(), &ctx)
        .await
        .expect("fine");
    assert_eq!(track.state().kept.branches, ["main", "retry", "other"]);
    TurnEndHook::call(&own, TurnEndInput::new(turn, TurnReason::Completed), &ctx)
        .await
        .expect("fine");
    assert_eq!(track.state().turn, None);
}

#[tokio::test]
async fn a_command_ends_with_what_is_new_meanwhile() {
    let world = World::new();
    world.opened(312, "retry");
    let checks = |how: [&'static str; 3]| {
        world.on_github(312, |pull| {
            let names = ["macOS", "lint", "e2e"].map(str::to_owned);
            pull.checks = names.into_iter().zip(how).collect();
        });
    };
    checks(["FAILURE", "", ""]);
    let track = world.follow(312, Settings::default()).await;
    world.step().await;
    track.state().turn = Some(TurnId::from("own_1"));
    checks(["FAILURE", "FAILURE", ""]);
    world.step().await;
    let own = Own {
        hub: Arc::clone(&world.hub),
        around: world.around.clone(),
    };
    let ctx = world.ctx();
    let mut input = output();
    input.output.text = "ok\n".to_owned();
    let answer = ToolAfterHook::call(&own, input, &ctx).await.expect("fine");
    let ToolAfterAnswer::Continue { patch: Some(patch) } = answer else {
        panic!("{answer:?}");
    };
    assert!(
        patch
            .text
            .starts_with("ok\n\nauto-merge: the check \"lint\" failed on #312 as well"),
        "{}",
        patch.text
    );
    let answer = ToolAfterHook::call(&own, output(), &ctx).await;
    assert_eq!(answer.expect("fine"), ToolAfterAnswer::unchanged(), "once");
}

#[tokio::test]
async fn the_owners_next_message_carries_what_they_were_told() {
    let world = World::new();
    world.opened(312, "retry");
    world.on_github(312, |pull| pull.checks[0].1 = "FAILURE");
    world.follow(312, Settings::NOTHING).await;
    world.step().await;
    let own = Own {
        hub: Arc::clone(&world.hub),
        around: world.around.clone(),
    };
    let ctx = world.ctx();
    let mut other = UserMessageInput::new("hello");
    other.from = Some("an issue".to_owned());
    let answer = UserMessageHook::call(&own, other, &ctx)
        .await
        .expect("fine");
    assert_eq!(
        answer,
        UserMessageAnswer::unchanged(),
        "that is not the owner"
    );
    let mine = UserMessageInput::new("fix it for me");
    let answer = UserMessageHook::call(&own, mine.clone(), &ctx)
        .await
        .expect("fine");
    let UserMessageAnswer::Continue { patch: Some(patch) } = answer else {
        panic!("{answer:?}");
    };
    let again = UserMessageHook::call(&own, mine.clone(), &ctx).await;
    assert_ne!(
        again.expect("fine"),
        UserMessageAnswer::unchanged(),
        "the message was refused, so nothing was told"
    );
    patch.was_told();
    assert_eq!(patch.input, "fix it for me");
    assert!(
        patch
            .note
            .expect("facts, as Servo's words")
            .contains("Act on one only if their message asks")
    );
    let answer = UserMessageHook::call(&own, mine, &ctx).await.expect("fine");
    assert_eq!(answer, UserMessageAnswer::unchanged(), "once");
}

#[tokio::test]
async fn an_agents_commits_are_looked_for_and_an_end_forgets_the_session() {
    let world = World::new();
    world.opened(312, "retry");
    let track = world.follow(312, Settings::default()).await;
    track.state().unpushed.clear();
    let ctx = world.ctx();
    let below = Below(Arc::clone(&world.hub));
    let ended = || TurnEndInput::new(TurnId::from("turn_9"), TurnReason::Completed);
    TurnEndHook::call(&below, ended(), &ctx)
        .await
        .expect("fine");
    assert!(track.state().unpushed.contains_key(&312));
    let own = Own {
        hub: Arc::clone(&world.hub),
        around: world.around.clone(),
    };
    let session = SessionInfo::new(
        SessionId::from("ses_1"),
        world.project.display().to_string(),
        "test".to_owned(),
        "test".to_owned(),
        "chat_completions".to_owned(),
        "none".to_owned(),
        "0.0.0".to_owned(),
        Sha256Hex::new("0"),
        None,
    );
    let end = SessionEndInput::new(session, EndReason::Completed);
    SessionEndHook::call(&own, end, &ctx).await.expect("fine");
    assert!(world.hub.known().is_none());
    assert!(!world.is_held());
    assert_eq!(own_faults(&own), [FaultPolicy::FailOpen; 2]);
}

/// What happens to the owner's message and turn when the plugin fails: nothing.
fn own_faults(own: &Own) -> [FaultPolicy; 2] {
    [
        TurnStartHook::fault_policy(own),
        UserMessageHook::fault_policy(own),
    ]
}
