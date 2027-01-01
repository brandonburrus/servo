//! Handing a session's work on, whose message a copy of it writes.

use servo_agent_plugin_sdk::protocol::connection::HandoffTo;

use super::*;

fn last_asked(model: &Model) -> String {
    let asked = model.asked();
    let last = asked.last().expect("the model was asked");
    serde_json::to_string(last.messages.last().expect("a message")).expect("it serializes")
}

/// The message is the model's, and all the session's record gets of it is what it used.
#[tokio::test]
async fn a_handoff_is_written_beside_the_session() {
    let model = Model::new([Play::Say("the first answer"), Play::Say("  Finish it.\n")]);
    let parent = parent(&model);
    parent.say("first").await;
    let before = parent.fanout.committed().len();

    let draft = parent
        .handle
        .handoff("add the tests", &HandoffTo::NewSession)
        .await
        .expect("it is written");

    assert_eq!(draft.text, "Finish it.");
    assert!(!draft.cut_off);
    let asked = last_asked(&model);
    assert!(asked.contains("Next: add the tests"), "{asked}");
    assert_eq!(
        model.asked()[1].messages.len(),
        3,
        "the conversation and the request"
    );
    let [EventPayload::ModelSideRequest { purpose, .. }] = &parent.since(before)[..] else {
        panic!("one record: {:?}", parent.since(before));
    };
    assert_eq!(purpose, "handoff");
    let record = String::from_utf8(parent.record()).expect("JSON");
    assert!(!record.contains("Finish it."), "{record}");
}

/// A model that asks for a command is told there is none, and writes it then.
#[tokio::test]
async fn a_command_asked_for_in_a_handoff_is_refused() {
    let model = Model::new([
        Play::Say("the first answer"),
        Play::Call("git status".to_owned()),
        Play::Say("Finish it."),
    ]);
    let parent = parent(&model);
    parent.say("first").await;

    let draft = parent.handle.handoff("", &HandoffTo::NewSession).await;

    assert_eq!(draft.expect("it is written").text, "Finish it.");
    let asked = last_asked(&model);
    assert!(asked.contains("tools are disabled"), "{asked}");
}

#[tokio::test]
async fn a_handoff_the_output_limit_cut_says_so() {
    let model = Model::new([Play::Say("the first answer"), Play::Cut("Finish the")]);
    let parent = parent(&model);
    parent.say("first").await;

    let draft = parent
        .handle
        .handoff("", &HandoffTo::NewSession)
        .await
        .expect("what there is of it");

    assert_eq!(draft.text, "Finish the");
    assert!(draft.cut_off);
}

#[tokio::test]
async fn a_handoff_with_nothing_in_it_is_an_error() {
    let model = Model::new([Play::Say("the first answer"), Play::Say(" ")]);
    let parent = parent(&model);
    parent.say("first").await;

    let refused = parent.handle.handoff("", &HandoffTo::NewSession).await;

    let said = refused.expect_err("there is no message").to_string();
    assert!(said.contains("the model wrote nothing"), "{said}");
}

#[tokio::test]
async fn a_session_with_no_finished_turn_has_nothing_to_hand_off() {
    let model = Model::new([]);
    let parent = parent(&model);

    let refused = parent.handle.handoff("", &HandoffTo::NewSession).await;

    let said = refused.expect_err("nothing was done").to_string();
    assert!(said.contains("nothing to hand off yet"), "{said}");
    assert!(model.asked().is_empty(), "nobody asked the model");
}

#[tokio::test]
async fn a_session_with_a_turn_running_is_not_handed_off() {
    let model = Model::new([Play::Say("the first answer"), Play::Silence]);
    let parent = parent(&model);
    parent.say("first").await;
    parent
        .handle
        .send(servo_agent_plugin_sdk::Input::new("second"))
        .await
        .expect("it is taken");
    until("the second turn's request", || model.asked().len() == 2).await;

    let refused = parent.handle.handoff("", &HandoffTo::NewSession).await;

    assert!(matches!(refused, Err(Error::Busy(_))), "{refused:?}");
    assert_eq!(model.asked().len(), 2, "nobody asked the model");
}

/// The copy is asked through what hides a secret from the model, and what it says is
/// scrubbed before it is sent on.
#[tokio::test]
async fn a_secret_is_in_neither_the_request_nor_the_draft() {
    let model = Model::new([
        Play::Say("the first answer"),
        Play::Say("Log in with hunter2."),
    ]);
    let parent = tuned(
        &model,
        |_| {},
        |session| {
            session.set_redaction(crate::plugins::RedactionBoundary::new(
                Some(Arc::new(Hides)),
                None,
            ));
        },
    );
    parent.say("first").await;

    let draft = parent
        .handle
        .handoff("log in with hunter2", &HandoffTo::NewSession)
        .await
        .expect("it is written");

    assert_eq!(draft.text, "Log in with [redacted].");
    let asked = last_asked(&model);
    assert!(!asked.contains("hunter2"), "{asked}");
}

/// Whoever stops waiting drops the call, and the request goes with it.
#[tokio::test]
async fn dropping_a_handoff_cancels_its_request() {
    let model = Model::new([Play::Say("the first answer"), Play::Silence]);
    let parent = parent(&model);
    parent.say("first").await;

    tokio::select! {
        outcome = parent.handle.handoff("", &HandoffTo::NewSession) => {
            panic!("a silent model answered: {outcome:?}")
        }
        () = until("the request to be sent", || {
            model.streams.load(Ordering::SeqCst) == 1
        }) => {}
    }

    until("the request to be dropped", || {
        model.streams.load(Ordering::SeqCst) == 0
    })
    .await;
}
