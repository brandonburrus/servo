use std::sync::atomic::Ordering;
use std::time::Duration;

use servo_agent_plugin_sdk::{
    EndReason, Event, EventPayload, Input, OnAsk, QuestionOutcome, RunTerms, WorkOrigin,
};

use super::*;
use crate::agents::tests::{Top, World, eventually};

async fn attended() -> Top {
    let world = Arc::new(World::default());
    world.attended.store(true, Ordering::SeqCst);
    Top::over(world).await
}

fn turn(cause: &str, text: &str) -> OwnTurn {
    OwnTurn::new("watcher", cause, text)
}

fn question() -> QuestionRequest {
    QuestionRequest::new("Merge it?").with_choices(vec!["Yes".to_owned(), "No".to_owned()], false)
}

/// What each turn that nobody typed was from, with what the model read of it.
fn activated(events: &[Event]) -> Vec<(WakeTrigger, String)> {
    let texts = events.iter().filter_map(|event| match &event.payload {
        EventPayload::DeveloperMessage {
            content,
            trigger: Some(trigger),
            ..
        } => Some((trigger.clone(), content.clone())),
        _ => None,
    });
    texts.collect()
}

/// It waits for what the session does already, and the model reads what somebody else wrote
/// as theirs.
#[tokio::test]
async fn a_plugin_has_the_session_take_a_turn() {
    let top = attended().await;
    top.session.send(Input::new("hold:a")).await.expect("sent");
    let outside = vec![("tests".to_owned(), "it broke".to_owned())];
    let own = turn("a failed check", "Fix it.").with_outside(outside);
    let named = top.model.start_turn(own).await.expect("queued");
    assert!(activated(&top.events()).is_empty(), "the first one runs");
    assert_eq!(top.model.work_origin(), Some(WorkOrigin::Owner));
    // The model hears the last message of a person again in the second turn.
    top.world.open("a");
    top.world.open("a");
    let outcome = top.session.wait_idle().await.expect("both end");
    assert_eq!(outcome.turn_id, named);
    assert_eq!(top.model.work_origin(), Some(WorkOrigin::Outside));

    let activated = activated(&top.events());
    let [(trigger, text)] = activated.as_slice() else {
        panic!("{activated:?}");
    };
    let expected = WakeTrigger::Plugin {
        plugin: "watcher".to_owned(),
        cause: "a failed check".to_owned(),
        asked: None,
    };
    assert_eq!(*trigger, expected);
    let (own, theirs) = text.split_once("\n\n").expect("two parts");
    assert_eq!(own, "Fix it.");
    assert!(theirs.contains("it broke") && theirs.contains("tests"));
    assert_ne!(theirs.trim(), "it broke", "it says whose words these are");
}

#[tokio::test]
async fn a_turn_is_refused_where_it_cannot_be_taken() {
    let top = attended().await;
    let outside = vec![("a name with spaces".to_owned(), "text".to_owned())];
    let own = turn("a check", "Fix it.").with_outside(outside);
    assert!(top.model.start_turn(own).await.is_err());
    assert!(top.session.standing().finished, "nothing was counted");

    top.closer.close(EndReason::Completed).await.expect("ended");
    assert!(
        top.model
            .start_turn(turn("a check", "Fix it."))
            .await
            .is_err()
    );
    assert!(
        OwnWork::default().stay_open().is_none(),
        "nothing drives it"
    );
}

/// The question is in the log like one of the model's, and the session is at work until it
/// has an answer.
#[tokio::test]
async fn a_plugin_asks_the_owner() {
    let top = attended().await;
    let model = Arc::clone(&top.model);
    let asked = tokio::spawn(async move { model.ask_owner(question()).await });
    let id = eventually(|| {
        top.events()
            .into_iter()
            .find_map(|event| match event.payload {
                EventPayload::QuestionRequested { question_id, .. } => Some(question_id),
                _ => None,
            })
    })
    .await;
    assert!(matches!(
        top.events()[0].payload,
        EventPayload::SessionCreated { .. }
    ));
    assert!(!top.session.standing().finished);
    let reply = QuestionReply::AnsweredChoices {
        choices: vec!["Yes".to_owned()],
        context: None,
    };
    let answered = top.session.resolve_question(&id, reply.clone()).await;
    answered.expect("taken");
    let said = asked.await.expect("no panic").expect("asked");
    assert_eq!(said, Some(reply));
    assert!(top.session.standing().finished);
}

/// A question that no longer matters is taken back, and nobody can answer it.
#[tokio::test]
async fn a_question_is_taken_back() {
    let top = attended().await;
    let model = Arc::clone(&top.model);
    let asked = tokio::spawn(async move { model.ask_owner(question()).await });
    let resolved = |wanted: bool| {
        let events = top.events();
        events.into_iter().find_map(|event| match event.payload {
            EventPayload::QuestionRequested { .. } if !wanted => Some(None),
            EventPayload::QuestionResolved { outcome, .. } if wanted => Some(Some(outcome)),
            _ => None,
        })
    };
    eventually(|| resolved(false)).await;
    asked.abort();
    let outcome = eventually(|| resolved(true)).await;
    assert!(
        matches!(outcome, Some(QuestionOutcome::Cancelled)),
        "{outcome:?}"
    );
    eventually(|| top.session.standing().finished.then_some(())).await;
}

/// A run that nobody watches does not wait for an answer that never comes.
#[tokio::test]
async fn a_run_without_an_owner_asks_nothing() {
    let world = Arc::new(World::default());
    let terms = RunTerms::default().with_on_ask(Some(OnAsk::Refuse));
    *world.run.lock().expect("run") = Some(crate::HeldRun::new(terms));
    let top = Top::over(world).await;
    let answer = top.model.ask_owner(question()).await;
    assert_eq!(answer.expect("no answer is no failure"), None);
}

/// The same for a run in a shell, which has no terms that say so.
#[tokio::test]
async fn a_headless_run_asks_nothing() {
    let top = Top::over(Arc::new(World::default())).await;
    let answer = top.model.ask_owner(question()).await;
    assert_eq!(answer.expect("no answer is no failure"), None);
}

/// It reaches an owner who looks elsewhere, whatever the session does.
#[tokio::test]
async fn a_plugin_has_news_for_the_owner() {
    let top = attended().await;
    top.model.tell_owner(OwnerNews::AutoMergePaused);
    top.model.tell_owner(OwnerNews::AutoMerged);
    let wanted = top.world.wanted.lock().expect("wanted").clone();
    let lines = wanted.iter().map(|(_, payload)| {
        let owner = servo_agent_plugin_sdk::Notifications::default();
        owner.notice(payload).expect("worth one").line
    });
    assert_eq!(
        lines.collect::<Vec<_>>(),
        [
            "Needs you: Auto-Merge is paused",
            "Auto-Merge merged a pull request"
        ]
    );
}

/// What holds a session open keeps it from being empty and not from being finished.
#[tokio::test]
async fn a_session_stays_open_while_it_is_held() {
    let top = attended().await;
    top.session.send(Input::new("one")).await.expect("sent");
    top.session.wait_idle().await.expect("it ends");
    let first = top.model.stay_open().expect("held");
    let second = top.model.stay_open().expect("held");
    drop(first);
    tokio::time::sleep(Duration::from_millis(20)).await;
    let standing = top.session.standing();
    assert!(standing.finished && !standing.empty, "{standing:?}");
    drop(second);
    assert!(top.session.standing().empty);
}

/// A plugin that would start a turn hears that something else will.
#[tokio::test]
async fn a_session_says_whether_it_goes_on_by_itself() {
    let top = attended().await;
    assert!(!top.model.goes_on());
    let held = top.model.stay_open().expect("held");
    assert!(top.model.goes_on(), "a plugin keeps it open");
    drop(held);
    assert!(!top.model.goes_on());
    let model = Arc::clone(&top.model);
    let asked = tokio::spawn(async move { model.ask_owner(question()).await });
    eventually(|| top.model.goes_on().then_some(())).await;
    asked.abort();
    eventually(|| (!top.model.goes_on()).then_some(())).await;
    assert!(!OwnWork::default().goes_on(), "nothing drives it");
}

#[tokio::test]
async fn a_plugin_keeps_an_event_and_asks_for_the_config_only_while_the_session_runs() {
    let top = attended().await;
    let data = serde_json::json!({"workflow": "fix"});
    top.model
        .log_event("watcher", "seen", data.clone())
        .expect("it is kept");
    let events = top.events();
    assert!(matches!(
        events[0].payload,
        EventPayload::SessionCreated { .. }
    ));
    let kept = events.iter().any(|event| {
        matches!(&event.payload, EventPayload::PluginEvent { plugin, kind, data: said }
            if plugin == "watcher" && kind == "seen" && *said == data)
    });
    assert!(kept, "{events:?}");

    top.model.apply_config_later().expect("it is asked for");
    top.closer.close(EndReason::Completed).await.expect("ended");
    assert!(top.model.apply_config_later().is_err());
}

/// Hands the project that `place` is in to a plugin that holds it, when one asks.
fn can_be_held(place: &crate::Place) {
    let make =
        |_| Ok(Arc::new(crate::LocalExecutor::new()) as Arc<dyn servo_agent_plugin_sdk::Executor>);
    let executors = crate::HeldExecutors::new(Box::new(make), true);
    place.hold.install(executors);
}

fn hold_by(plugin: &str) -> servo_agent_plugin_sdk::HoldRequest {
    let places = vec!["$SESSION/scratch".to_owned()];
    servo_agent_plugin_sdk::HoldRequest::new(plugin, "Plan mode is on.", places)
}

/// The log has it, so that the session is held again when it is resumed.
#[tokio::test]
async fn a_plugin_holds_the_project_until_it_lets_go() {
    let top = attended().await;
    assert!(top.session.project_hold().is_none());
    let refused = top.model.hold_project(hold_by("plan")).await;
    assert!(refused.is_err(), "nothing here can enforce it");
    assert!(!top.model.read_only());

    can_be_held(top.hosting.place());
    let held = top.session.hold_project(hold_by("plan")).await;
    assert!(held.expect("held").enforced);
    let holds = top.model.project_hold().expect("held");
    assert_eq!((holds.plugin.as_str(), holds.git), ("plan", false));
    assert!(top.session.read_only());
    let recorded = crate::recorded_hold(&top.events()).expect("in the log");
    assert_eq!(recorded.plugin, "plan");
    assert_eq!(recorded.places, ["$SESSION/scratch"]);
    assert!(top.model.hold_project(hold_by("other")).await.is_err());

    top.model.release_project("other").expect("nothing of it");
    assert!(top.model.read_only(), "only its own plugin lets go");
    top.session.release_project("plan").expect("let go");
    assert!(top.model.project_hold().is_none() && !top.model.read_only());
    assert!(crate::recorded_hold(&top.events()).is_none());
    let released = |event: &Event| matches!(event.payload, EventPayload::ProjectReleased { .. });
    assert_eq!(top.events().iter().filter(|it| released(it)).count(), 1);
}

/// Otherwise nobody could ever let the project go.
#[tokio::test]
async fn the_project_is_let_go_when_the_plugin_is_gone() {
    let world = Arc::new(World::default());
    let place = crate::Place::default();
    can_be_held(&place);
    let (mut session, _fanout) = world.session("sess_top".into(), 0, None, place.clone());
    assert!(session.release_without_plugin().is_none());
    place.hold.restore(hold_by("plan"));
    assert!(place.is_read_only());
    let warning = session.release_without_plugin().expect("it is told");
    assert!(warning.message.starts_with("the plan plugin kept commands"));
    assert!(!place.is_read_only());
    assert!(session.release_without_plugin().is_none());
}

/// What it pins for a plugin takes the place of what it pinned for it before.
#[tokio::test]
async fn a_plugin_tells_the_model_something_that_stays() {
    use servo_agent_plugin_sdk::Told;
    let top = attended().await;
    let edits = || {
        let edits = top
            .events()
            .into_iter()
            .filter_map(|event| match event.payload {
                EventPayload::ContextEdit { edit } => Some(edit),
                _ => None,
            });
        edits.collect::<Vec<_>>()
    };
    let said = |text: &str| {
        top.events()
            .into_iter()
            .find_map(|event| match event.payload {
                EventPayload::DeveloperMessage {
                    msg_id, content, ..
                } if content == text => Some(msg_id),
                _ => None,
            })
    };
    for (text, by_surface) in [("Plan one.", false), ("Plan two.", true)] {
        let told = Told::new("plan", text)
            .with_starts_turn(true)
            .with_pin(Some("has the plan.".to_owned()));
        match by_surface {
            true => top.session.tell_model(told),
            false => top.model.tell_model(told),
        }
        .expect("told");
        eventually(|| said(text)).await;
        eventually(|| top.session.standing().finished.then_some(())).await;
        let pins = servo_agent_plugin_sdk::plugin_pins(&edits());
        let expected = (
            said(text).expect("said"),
            "plan".to_owned(),
            "has the plan.".to_owned(),
        );
        assert_eq!(pins, [expected]);
    }
    let told = Told::new("plan", "By the way.");
    top.session.tell_model(told).expect("told");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(said("By the way.").is_none(), "it waits for a turn");
    top.session.send(Input::new("go")).await.expect("sent");
    eventually(|| said("By the way.")).await;
}

#[tokio::test]
async fn a_review_is_answered_or_put_off() {
    use servo_agent_plugin_sdk::protocol::{QuestionReview, ReviewChoice, ReviewPart, ReviewTab};
    use servo_agent_plugin_sdk::{QuestionPage, ReviewReply};
    let reviewed = || {
        let tab = ReviewTab::new("Plan", vec![ReviewPart::markdown("# Keep it")]);
        let answers = vec![ReviewChoice::new("approve", "Approve", "")];
        let review = QuestionReview::new(vec![tab], "A plan").with_answers(answers);
        let page = QuestionPage::new(vec!["Plan".to_owned()], "Keep it".to_owned(), Vec::new())
            .with_review(Some(Box::new(review)));
        QuestionRequest::new("Keep it?")
            .with_choices(vec!["Approve".to_owned()], false)
            .with_only_choices()
            .with_page(page)
    };
    for (reply, expected) in [
        (
            ReviewReply::new("approve", "Keep it."),
            QuestionOutcome::Answered,
        ),
        (ReviewReply::later("Think."), QuestionOutcome::Declined),
    ] {
        let top = attended().await;
        let model = Arc::clone(&top.model);
        let asks = reviewed();
        let asked = tokio::spawn(async move { model.ask_owner(asks).await });
        let id = eventually(|| {
            let events = top.events();
            events.into_iter().find_map(|event| match event.payload {
                EventPayload::QuestionRequested { question_id, .. } => Some(question_id),
                _ => None,
            })
        })
        .await;
        let reply = QuestionReply::Reviewed(reply);
        let answered = top.session.resolve_question(&id, reply.clone()).await;
        answered.expect("taken");
        let said = asked.await.expect("no panic").expect("asked");
        assert_eq!(said, Some(reply));
        let outcome = top
            .events()
            .into_iter()
            .find_map(|event| match event.payload {
                EventPayload::QuestionResolved { outcome, .. } => Some(outcome),
                _ => None,
            });
        assert_eq!(outcome, Some(expected));
    }
}
