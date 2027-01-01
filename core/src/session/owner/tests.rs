use std::sync::Mutex as StdMutex;

use servo_agent_plugin_sdk::{
    ApprovalDecision, ApprovalId, CallId, CommittedPayload, Event, OnAsk, PermissionAccess,
    PermissionAnswer, PermissionCause, PermissionId, PermissionItem, PermissionMode,
    PermissionPattern, PermissionVerdict, QuestionId, QuestionOutcome, QuestionReply,
    QuestionRequest, RunTerms,
};
use tokio::sync::oneshot;

use super::{Answer, Given, Nobody, OwnerRequests, Waiting};
use crate::events::DiscardEvents;
use crate::events::{Emitter, EventSink};

#[derive(Clone, Default)]
struct Recorded(std::sync::Arc<StdMutex<Vec<Event>>>);

impl EventSink for Recorded {
    fn write(&self, event: Event) -> std::io::Result<()> {
        self.0.lock().expect("recorded").push(event);
        Ok(())
    }
}

/// The record that the question `id` was asked.
fn requested(id: &str) -> CommittedPayload {
    let asked = QuestionRequest::new("go on?");
    CommittedPayload::QuestionRequested {
        question_id: QuestionId::from(id),
        call_id: CallId::from("call_1"),
        question: asked.question,
        title: asked.title,
        choices: asked.choices,
        multiple: asked.multiple,
        allow_blank: asked.allow_blank,
        own_words: asked.own_words,
        look: asked.look,
        page: asked.page,
        agent: None,
        steps: Vec::new(),
        later: false,
    }
}

#[test]
fn a_question_id_cannot_resolve_an_approval() {
    let requests = std::sync::Arc::new(OwnerRequests::default());
    let _receiver = requests.wait_for(ApprovalId::from("apr_1"), true, true);

    let refused = requests.resolve_question(
        &QuestionId::from("apr_1"),
        QuestionReply::Answered("yes".to_owned()),
    );

    assert!(refused.is_err());
    assert!(
        requests
            .resolve_approval(&ApprovalId::from("apr_1"), ApprovalDecision::Deny)
            .is_ok()
    );
}

#[test]
fn an_approval_id_cannot_resolve_a_question() {
    let requests = std::sync::Arc::new(OwnerRequests::default());
    let recorded = Recorded::default();
    let (_receiver, guard) = requests
        .begin_question(
            QuestionId::from("q_1"),
            CallId::from("call_1"),
            Emitter::new(std::sync::Arc::new(recorded)),
            None,
        )
        .expect("question registers");

    let refused = requests.resolve_approval(&ApprovalId::from("q_1"), ApprovalDecision::AllowOnce);

    assert!(refused.is_err());
    assert_eq!(requests.pending_questions(), 1);
    drop(guard);
}

#[test]
fn a_question_during_a_run_is_refused_and_does_not_wait() {
    let requests = std::sync::Arc::new(OwnerRequests::default());
    let ask = |id: &str| {
        requests.begin_question(
            QuestionId::from(id),
            CallId::from("call_1"),
            Emitter::new(std::sync::Arc::new(DiscardEvents)),
            None,
        )
    };
    for run in [OnAsk::Refuse, OnAsk::Fail] {
        requests.hold_to(&RunTerms::default().with_on_ask(Some(run)));
        let refused = ask("q_1").err().expect("refused").to_string();
        assert!(refused.contains("nobody is there to answer"), "{refused}");
        assert_eq!(requests.pending_questions(), 0);
    }
    for run in [Some(OnAsk::Wait), None] {
        requests.hold_to(&RunTerms::default().with_on_ask(run));
        let _asked = ask("q_1").expect("asked");
        assert_eq!(requests.pending_questions(), 1);
    }
}

#[test]
fn an_answer_resolves_once_and_an_unknown_one_is_refused() {
    let requests = std::sync::Arc::new(OwnerRequests::default());
    let recorded = Recorded::default();
    let (receiver, guard) = requests
        .begin_question(
            QuestionId::from("q_1"),
            CallId::from("call_1"),
            Emitter::new(std::sync::Arc::new(recorded)),
            None,
        )
        .expect("question registers");

    requests
        .resolve_question(&QuestionId::from("q_1"), QuestionReply::Declined)
        .expect("pending");
    assert_eq!(
        receiver.blocking_recv().unwrap(),
        Ok(QuestionReply::Declined)
    );
    assert!(
        requests
            .resolve_question(&QuestionId::from("q_1"), QuestionReply::Declined)
            .is_err(),
        "already resolved"
    );
    assert!(
        requests
            .resolve_question(&QuestionId::from("q_2"), QuestionReply::Declined)
            .unwrap_err()
            .to_string()
            .contains("no question q_2 is pending")
    );
    assert_eq!(requests.pending_questions(), 0);
    drop(guard);
}

#[test]
fn a_blank_answer_is_not_sent() {
    let requests = std::sync::Arc::new(OwnerRequests::default());
    let (_receiver, guard) = requests
        .begin_question(
            QuestionId::from("q_1"),
            CallId::from("call_1"),
            Emitter::new(std::sync::Arc::new(DiscardEvents)),
            None,
        )
        .expect("question registers");

    assert!(
        requests
            .resolve_question(
                &QuestionId::from("q_1"),
                QuestionReply::Answered(" \n ".to_owned())
            )
            .is_err()
    );
    assert_eq!(requests.pending_questions(), 1);
    drop(guard);
}

#[test]
fn a_free_form_question_refuses_a_choice_reply() {
    let requests = std::sync::Arc::new(OwnerRequests::default());
    let (_receiver, guard) = requests
        .begin_question(
            QuestionId::from("q_1"),
            CallId::from("call_1"),
            Emitter::new(std::sync::Arc::new(DiscardEvents)),
            None,
        )
        .expect("question registers");

    assert!(
        requests
            .resolve_question(
                &QuestionId::from("q_1"),
                QuestionReply::AnsweredChoices {
                    choices: vec!["Yes".to_owned()],
                    context: None,
                }
            )
            .is_err()
    );
    assert_eq!(requests.pending_questions(), 1);
    drop(guard);
}

#[test]
fn a_choice_question_takes_only_offered_choices_and_respects_multiple() {
    let requests = std::sync::Arc::new(OwnerRequests::default());
    let recorded = Recorded::default();
    let (receiver, guard) = requests
        .begin_question_with_choices(
            QuestionId::from("q_1"),
            CallId::from("call_1"),
            &QuestionRequest::new("Which?")
                .with_choices(vec!["Lint".to_owned(), "Tests".to_owned()], false),
            Emitter::new(std::sync::Arc::new(recorded.clone())),
            None,
        )
        .expect("question registers");

    assert!(
        requests
            .resolve_question(
                &QuestionId::from("q_1"),
                QuestionReply::Answered("Tests".to_owned())
            )
            .is_err(),
        "a choice question refuses free-form text"
    );
    for (choices, context) in [
        (vec![], None),
        (vec!["Other".to_owned()], None),
        (vec!["Lint".to_owned(), "Tests".to_owned()], None),
        (vec!["Tests".to_owned(), "Tests".to_owned()], None),
        (vec!["Tests".to_owned()], Some("  ".to_owned())),
    ] {
        assert!(
            requests
                .resolve_question(
                    &QuestionId::from("q_1"),
                    QuestionReply::AnsweredChoices { choices, context }
                )
                .is_err(),
            "invalid choice reply"
        );
    }
    let reply = QuestionReply::AnsweredChoices {
        choices: vec!["Tests".to_owned()],
        context: Some("keep both".to_owned()),
    };
    requests
        .resolve_question(&QuestionId::from("q_1"), reply.clone())
        .expect("one offered choice with context");
    assert_eq!(receiver.blocking_recv().unwrap(), Ok(reply));
    drop(guard);

    let (receiver, guard) = requests
        .begin_question_with_choices(
            QuestionId::from("q_2"),
            CallId::from("call_1"),
            &QuestionRequest::new("Which?")
                .with_choices(vec!["Lint".to_owned(), "Tests".to_owned()], true),
            Emitter::new(std::sync::Arc::new(recorded)),
            None,
        )
        .expect("question registers");
    let reply = QuestionReply::AnsweredChoices {
        choices: vec!["Lint".to_owned(), "Tests".to_owned()],
        context: None,
    };
    requests
        .resolve_question(&QuestionId::from("q_2"), reply.clone())
        .expect("both choices");
    assert_eq!(receiver.blocking_recv().unwrap(), Ok(reply));
    drop(guard);
}

#[test]
fn a_review_takes_one_of_its_answers_or_none_for_now() {
    use servo_agent_plugin_sdk::protocol::{
        QuestionPage, QuestionReview, ReviewChoice, ReviewReply,
    };
    let review = QuestionReview::default().with_answers(vec![ReviewChoice::new("ok", "Yes", "")]);
    let page = QuestionPage::default().with_review(Some(Box::new(review)));
    for (with_review, answer, fits) in [
        (true, Some("ok"), true),
        (true, None, true),
        (true, Some("other"), false),
        (false, Some("ok"), false),
    ] {
        let requests = std::sync::Arc::new(OwnerRequests::default());
        let mut asked = QuestionRequest::new("Which?").with_choices(vec!["Yes".to_owned()], false);
        if with_review {
            asked = asked.with_page(page.clone());
        }
        let (_receiver, _guard) = requests
            .begin_question_with_choices(
                QuestionId::from("q_1"),
                CallId::from("call_1"),
                &asked,
                Emitter::new(std::sync::Arc::new(Recorded::default())),
                None,
            )
            .expect("question registers");
        let mut reply = ReviewReply::later("a note");
        reply.answer = answer.map(str::to_owned);
        let resolved =
            requests.resolve_question(&QuestionId::from("q_1"), QuestionReply::Reviewed(reply));
        assert_eq!(resolved.is_ok(), fits, "{with_review} {answer:?}");
    }
}

#[test]
fn own_words_answer_a_choice_question_only_when_it_takes_them() {
    for takes_them in [true, false] {
        let requests = std::sync::Arc::new(OwnerRequests::default());
        let (receiver, _guard) = requests
            .begin_question_with_choices(
                QuestionId::from("q_1"),
                CallId::from("call_1"),
                &QuestionRequest::new("Which?")
                    .with_choices(vec!["Lint".to_owned(), "Tests".to_owned()], false)
                    .with_own_words(takes_them),
                Emitter::new(std::sync::Arc::new(Recorded::default())),
                None,
            )
            .expect("question registers");
        let answer = |context: Option<&str>| {
            let reply = QuestionReply::AnsweredChoices {
                choices: Vec::new(),
                context: context.map(str::to_owned),
            };
            requests.resolve_question(&QuestionId::from("q_1"), reply)
        };
        assert!(answer(None).is_err(), "no choice and no words");
        assert!(answer(Some(" \n")).is_err(), "blank words");
        assert_eq!(answer(Some("neither, ship it")).is_ok(), takes_them);
        if takes_them {
            assert!(matches!(
                receiver.blocking_recv().unwrap(),
                Ok(QuestionReply::AnsweredChoices { choices, context: Some(words) })
                    if choices.is_empty() && words == "neither, ship it"
            ));
        }
    }
}

#[test]
fn a_multi_choice_question_requires_a_unique_nonempty_selection() {
    let requests = std::sync::Arc::new(OwnerRequests::default());
    let recorded = Recorded::default();
    let (receiver, guard) = requests
        .begin_question_with_choices(
            QuestionId::from("q_1"),
            CallId::from("call_1"),
            &QuestionRequest::new("Which?")
                .with_choices(vec!["Lint".to_owned(), "Tests".to_owned()], true),
            Emitter::new(std::sync::Arc::new(recorded)),
            None,
        )
        .expect("question registers");

    for choices in [
        vec![],
        vec!["Lint".to_owned(), "Lint".to_owned()],
        vec!["Other".to_owned()],
    ] {
        assert!(
            requests
                .resolve_question(
                    &QuestionId::from("q_1"),
                    QuestionReply::AnsweredChoices {
                        choices,
                        context: None,
                    }
                )
                .is_err(),
            "invalid multi-select reply"
        );
    }
    let reply = QuestionReply::AnsweredChoices {
        choices: vec!["Tests".to_owned()],
        context: Some("only once".to_owned()),
    };
    requests
        .resolve_question(&QuestionId::from("q_1"), reply.clone())
        .expect("one choice is valid for multi-select");
    assert_eq!(receiver.blocking_recv().unwrap(), Ok(reply));
    drop(guard);
}

#[test]
fn a_duplicate_pending_question_id_is_refused_without_losing_the_first() {
    let requests = std::sync::Arc::new(OwnerRequests::default());
    let recorded = Recorded::default();
    let (first_receiver, first_guard) = requests
        .begin_question(
            QuestionId::from("q_1"),
            CallId::from("call_1"),
            Emitter::new(std::sync::Arc::new(recorded.clone())),
            None,
        )
        .expect("first question registers");

    let refused = requests.begin_question(
        QuestionId::from("q_1"),
        CallId::from("call_2"),
        Emitter::new(std::sync::Arc::new(recorded)),
        None,
    );
    assert!(refused.is_err());
    let message = refused.err().expect("refused").to_string();
    assert!(
        message.contains("question q_1 is already pending"),
        "{message}"
    );
    assert_eq!(requests.pending_questions(), 1);

    requests
        .resolve_question(
            &QuestionId::from("q_1"),
            QuestionReply::Answered("first".to_owned()),
        )
        .expect("original waiter remains pending");
    assert_eq!(
        first_receiver.blocking_recv().unwrap(),
        Ok(QuestionReply::Answered("first".to_owned()))
    );
    drop(first_guard);
    assert_eq!(requests.pending_questions(), 0);
}

#[test]
fn an_answer_resolved_before_the_guard_settles_is_not_overwritten_by_cancellation() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let requests = Arc::new(OwnerRequests::default());
    let recorded = Recorded::default();
    let releases = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&releases);
    let (receiver, guard) = requests
        .begin_question(
            QuestionId::from("q_1"),
            CallId::from("call_1"),
            Emitter::new(Arc::new(recorded.clone())),
            Some(Box::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            })),
        )
        .expect("question registers");
    assert!(guard.request(requested("q_1")));

    requests
        .resolve_question(
            &QuestionId::from("q_1"),
            QuestionReply::Answered("done".to_owned()),
        )
        .expect("resolve");
    // The waiter is dropped without reading the reply after resolution.
    drop(receiver);
    drop(guard);

    assert_eq!(releases.load(Ordering::SeqCst), 1);
    assert_eq!(requests.pending_questions(), 0);
    let events = recorded.0.lock().unwrap();
    assert_eq!(events.len(), 2);
    assert!(matches!(
        events[1].payload,
        servo_agent_plugin_sdk::EventPayload::QuestionResolved {
            outcome: servo_agent_plugin_sdk::QuestionOutcome::Answered,
            ..
        }
    ));
}

#[test]
fn cancelling_a_call_removes_only_that_calls_unanswered_questions() {
    let requests = std::sync::Arc::new(OwnerRequests::default());
    let recorded = Recorded::default();
    let call = CallId::from("call_1");
    let other = CallId::from("call_2");
    let (first_receiver, first) = requests
        .begin_question(
            QuestionId::from("q_1"),
            call.clone(),
            Emitter::new(std::sync::Arc::new(recorded.clone())),
            None,
        )
        .expect("first registers");
    let (_answered_receiver, answered) = requests
        .begin_question(
            QuestionId::from("q_2"),
            call.clone(),
            Emitter::new(std::sync::Arc::new(recorded.clone())),
            None,
        )
        .expect("second registers");
    let (_other_receiver, other_guard) = requests
        .begin_question(
            QuestionId::from("q_3"),
            other,
            Emitter::new(std::sync::Arc::new(recorded)),
            None,
        )
        .expect("other registers");
    assert!(first.request(requested("q_1")));
    assert!(answered.request(requested("q_2")));
    assert!(other_guard.request(requested("q_3")));

    requests
        .resolve_question(&QuestionId::from("q_2"), QuestionReply::Declined)
        .expect("answered before the call ended");
    answered.finish(servo_agent_plugin_sdk::QuestionOutcome::Cancelled);

    requests.cancel_questions_for_call(&call);

    assert!(first_receiver.blocking_recv().is_err());
    first.finish(servo_agent_plugin_sdk::QuestionOutcome::Answered);
    assert_eq!(
        requests.pending_questions(),
        1,
        "other call remains pending"
    );
    drop(other_guard);
}

#[test]
fn dropping_a_question_cancels_it_and_releases_once() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let requests = Arc::new(OwnerRequests::default());
    let recorded = Recorded::default();
    let releases = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&releases);
    let (_receiver, guard) = requests
        .begin_question(
            QuestionId::from("q_1"),
            CallId::from("call_1"),
            Emitter::new(Arc::new(recorded.clone())),
            Some(Box::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            })),
        )
        .expect("question registers");
    assert!(guard.request(requested("q_1")));

    drop(guard);

    assert_eq!(releases.load(Ordering::SeqCst), 1);
    assert_eq!(requests.pending_questions(), 0);
    let events = recorded.0.lock().unwrap();
    assert_eq!(events.len(), 2);
    assert!(matches!(
        events[1].payload,
        servo_agent_plugin_sdk::EventPayload::QuestionResolved {
            outcome: servo_agent_plugin_sdk::QuestionOutcome::Cancelled,
            ..
        }
    ));
}

#[test]
fn a_choice_answered_as_a_surface_shows_it_is_the_one_that_was_offered() {
    let requests = std::sync::Arc::new(OwnerRequests::default());
    let recorded = Recorded::default();
    let offered = "\u{202e}Tests".to_owned();
    let (receiver, guard) = requests
        .begin_question_with_choices(
            QuestionId::from("q_1"),
            CallId::from("call_1"),
            &QuestionRequest::new("Which?")
                .with_choices(vec!["Lint".to_owned(), offered.clone()], true),
            Emitter::new(std::sync::Arc::new(recorded.clone())),
            None,
        )
        .expect("question registers");
    let answer = |choices: &[&str]| QuestionReply::AnsweredChoices {
        choices: choices.iter().map(|choice| (*choice).to_owned()).collect(),
        context: None,
    };

    for refused in [&["Other"][..], &["Tests", "\u{202e}Tests"]] {
        assert!(
            requests
                .resolve_question(&QuestionId::from("q_1"), answer(refused))
                .is_err(),
            "{refused:?}"
        );
    }
    requests
        .resolve_question(&QuestionId::from("q_1"), answer(&["Tests"]))
        .expect("the choice as it is drawn");

    assert_eq!(receiver.blocking_recv().unwrap(), Ok(answer(&[&offered])));
    drop(guard);
}

/// A question about running `touch` and about writing `said`, which `readable` says
/// could be read whole.
fn asked(
    requests: &OwnerRequests,
    readable: bool,
) -> (PermissionId, oneshot::Receiver<Answer<Given>>) {
    let id = PermissionId::from("perm_1");
    let ask = PermissionVerdict::Ask;
    let by = || PermissionCause::mode(PermissionMode::Manual, None);
    let touch = PermissionItem::command(vec![Some("touch".to_owned())], ask, by());
    let said = PermissionItem::file("said", PermissionAccess::Write, ask, by());
    let items = vec![touch.suggesting("touch"), said.suggesting("said")];
    let answer = requests.wait_for_permission(id.clone(), items, readable);
    (id, answer)
}

#[test]
fn only_what_a_permission_question_asks_can_be_remembered() {
    let requests = OwnerRequests::default();
    let (id, mut answer) = asked(&requests, true);
    let touch = || PermissionPattern::command("touch");
    let said = |access| PermissionPattern::file("said", access);
    let write = PermissionAccess::Write;
    for (patterns, why) in [
        (vec![], "only be refused or allowed once"),
        (vec![PermissionPattern::command("a\nb")], "one line"),
        (vec![touch(), said(PermissionAccess::Read)], "file glob"),
        (vec![touch(), said(write), touch()], "more globs"),
    ] {
        let given = PermissionAnswer::Session(patterns);
        let refused = requests.resolve_permission(&id, given).unwrap_err();
        assert!(refused.to_string().contains(why), "{refused}");
    }
    // An entry would not settle a file, whoever writes it.
    let (_written, entries) = oneshot::channel();
    let always = requests.resolve_permission_always(&id, vec![touch()], entries);
    let refused = always.unwrap_err().to_string();
    assert!(refused.contains("would not settle"), "{refused}");
    assert!(answer.try_recv().is_err(), "it still waits");

    let given = PermissionAnswer::Session(vec![touch(), said(write)]);
    requests.resolve_permission(&id, given.clone()).unwrap();
    assert_eq!(answer.try_recv().unwrap().unwrap().answer, given);
}

#[test]
fn a_line_that_was_not_read_whole_is_answered_once_or_not_at_all() {
    let requests = OwnerRequests::default();
    let (id, mut answer) = asked(&requests, false);
    let kept = PermissionAnswer::Session(vec![PermissionPattern::command("touch")]);
    let refused = requests.resolve_permission(&id, kept).unwrap_err();
    assert!(refused.to_string().contains("allowed once"), "{refused}");
    requests
        .resolve_permission(&id, PermissionAnswer::Once)
        .unwrap();
    assert_eq!(
        answer.try_recv().unwrap().unwrap().answer,
        PermissionAnswer::Once
    );
}

/// A question goes to one answer, and to none when nobody waits for one any more.
#[test]
fn a_permission_question_that_is_settled_takes_no_answer() {
    let requests = OwnerRequests::default();
    let once = |id: &PermissionId| requests.resolve_permission(id, PermissionAnswer::Once);
    let (id, answer) = asked(&requests, true);
    once(&id).unwrap();
    assert!(once(&id).is_err(), "it was answered");
    drop(answer);

    let (id, _answer) = asked(&requests, true);
    requests.forget(Waiting::Permission(&id));
    assert!(once(&id).is_err(), "it was closed");

    let (id, answer) = asked(&requests, true);
    drop(answer);
    assert!(once(&id).is_err(), "whoever asked is gone");
}

/// Ask for one of each, and say how they are settled, which is nothing for as long as they
/// wait.
struct OneOfEach {
    approval: oneshot::Receiver<Answer<ApprovalDecision>>,
    permission: oneshot::Receiver<Answer<Given>>,
    question: oneshot::Receiver<Answer<QuestionReply>>,
    attempt: Option<super::QuestionAttempt>,
    recorded: Recorded,
}

impl OneOfEach {
    fn of(requests: &std::sync::Arc<OwnerRequests>, n: u8) -> Self {
        let recorded = Recorded::default();
        let (question, attempt) = requests
            .begin_question(
                QuestionId::new(format!("q_{n}")),
                CallId::from("call_1"),
                Emitter::new(std::sync::Arc::new(recorded.clone())),
                None,
            )
            .expect("question registers");
        assert!(attempt.request(requested(&format!("q_{n}"))));
        Self {
            approval: requests.wait_for(ApprovalId::new(format!("apr_{n}")), true, true),
            permission: asked(requests, true).1,
            question,
            attempt: Some(attempt),
            recorded,
        }
    }

    fn wait(&mut self) -> bool {
        self.approval.try_recv().is_err()
            && self.permission.try_recv().is_err()
            && self.question.try_recv().is_err()
    }

    fn are_refused(&mut self) {
        assert_eq!(self.approval.try_recv(), Ok(Err(Nobody)));
        let permission = self.permission.try_recv().expect("it is settled");
        assert_eq!(permission.unwrap_err(), Nobody);
        assert_eq!(self.question.try_recv(), Ok(Err(Nobody)));
        // The waiter can go before it reads that, and the log still says so.
        drop(self.attempt.take());
        let recorded = self.recorded.0.lock().expect("recorded");
        let said = format!("{recorded:?}");
        assert!(said.contains("Declined"), "{said}");
    }
}

#[test]
fn nothing_waits_for_an_owner_who_is_gone() {
    let requests = std::sync::Arc::new(OwnerRequests::default());
    let mut before = OneOfEach::of(&requests, 1);
    assert!(before.wait());
    requests.nobody_answers(true);
    before.are_refused();
    let mut meanwhile = OneOfEach::of(&requests, 2);
    meanwhile.are_refused();
    let late = requests.resolve_approval(&ApprovalId::from("apr_2"), ApprovalDecision::AllowOnce);
    assert!(late.is_err(), "it was refused");

    requests.nobody_answers(false);
    let mut after = OneOfEach::of(&requests, 3);
    assert!(after.wait(), "the owner is back");
    let given = requests.resolve_approval(&ApprovalId::from("apr_3"), ApprovalDecision::AllowOnce);
    assert!(given.is_ok());
}

/// Whichever comes first, a request is refused: one that was put down as the owner went
/// would hold up its turn for good.
#[test]
fn a_request_made_as_the_owner_goes_does_not_wait() {
    for _ in 0..500 {
        let requests = std::sync::Arc::new(OwnerRequests::default());
        let asking = {
            let requests = std::sync::Arc::clone(&requests);
            std::thread::spawn(move || OneOfEach::of(&requests, 1))
        };
        requests.nobody_answers(true);
        asking.join().expect("it asks").are_refused();
    }
}

/// Whoever waits for the answer reads that there is none on a task of its own, which can
/// run only after the log is closed.
#[test]
fn the_end_of_a_session_records_what_became_of_each_question() {
    let requests = std::sync::Arc::new(OwnerRequests::default());
    let recorded = Recorded::default();
    let emitter = Emitter::new(std::sync::Arc::new(recorded.clone()));
    let ask = |id: &str| {
        requests
            .begin_question(
                QuestionId::from(id),
                CallId::from("call_1"),
                emitter.clone(),
                None,
            )
            .map(|(_, asked)| asked)
    };
    let waits = ask("q_1").expect("it is asked");
    assert!(waits.request(requested("q_1")));
    let answered = ask("q_2").expect("it is asked");
    assert!(answered.request(requested("q_2")));
    requests
        .resolve_question(
            &QuestionId::from("q_2"),
            QuestionReply::Answered("yes".to_owned()),
        )
        .expect("it is answered");
    let being_asked = ask("q_3").expect("it is asked");

    requests.cancel_all_questions();
    emitter.release();

    let ends = || -> Vec<(String, QuestionOutcome)> {
        let events = recorded.0.lock().unwrap();
        let ends = events.iter().filter_map(|event| match &event.payload {
            servo_agent_plugin_sdk::EventPayload::QuestionResolved {
                question_id,
                outcome,
                said: None,
            } => Some((question_id.to_string(), *outcome)),
            _ => None,
        });
        ends.collect()
    };
    let expected = [
        ("q_1".to_owned(), QuestionOutcome::Cancelled),
        ("q_2".to_owned(), QuestionOutcome::Answered),
    ];
    assert_eq!(ends(), expected);
    waits.finish(QuestionOutcome::Cancelled);
    drop(answered);
    drop(being_asked);
    assert_eq!(ends(), expected, "each once");
    assert!(emitter.failure().is_none(), "nothing came too late");
    assert!(ask("q_4").is_err(), "a session that is over asks nothing");
}

#[test]
fn a_question_that_the_end_met_first_is_never_asked() {
    let requests = std::sync::Arc::new(OwnerRequests::default());
    let recorded = Recorded::default();
    let (_receiver, asked) = requests
        .begin_question(
            QuestionId::from("q_1"),
            CallId::from("call_1"),
            Emitter::new(std::sync::Arc::new(recorded.clone())),
            None,
        )
        .expect("it is asked");
    requests.cancel_all_questions();
    assert!(!asked.request(requested("q_1")));
    drop(asked);
    assert!(recorded.0.lock().unwrap().is_empty());
}
