use std::sync::{Arc, Mutex as StdMutex};

use servo_agent_plugin_sdk::{Event, QuestionStep};

use super::*;
use crate::events::EventSink;

#[derive(Clone, Default)]
struct Recorded(Arc<StdMutex<Vec<Event>>>);

impl EventSink for Recorded {
    fn write(&self, event: Event) -> std::io::Result<()> {
        self.0.lock().expect("recorded").push(event);
        Ok(())
    }
}

struct Room {
    owner: Arc<OwnerRequests>,
    log: Recorded,
    desk: LaterDesk,
}

impl Room {
    fn new() -> Self {
        let log = Recorded::default();
        let desk = LaterDesk {
            emitter: Emitter::new(Arc::new(log.clone())),
            mail: Mail::default(),
            redaction: None,
        };
        Self {
            owner: Arc::default(),
            log,
            desk,
        }
    }

    fn ask(&self, id: &str, request: QuestionRequest) -> Result<()> {
        let id = QuestionId::from(id);
        let request = request.for_later();
        let requested = request.clone().requested(id.clone(), "call_1".into(), None);
        self.owner
            .ask_later(id, request, requested, self.desk.clone())
    }

    fn say(&self, id: &str, reply: QuestionReply) -> Result<()> {
        self.owner.resolve_question(&QuestionId::from(id), reply)
    }

    /// What the model would read next, and whether it is worth a turn.
    fn told(&self) -> (bool, Vec<String>) {
        let wakes = self.desk.mail.waiting();
        let said = self.desk.mail.take().unwrap_or_default().said;
        (wakes, said.into_iter().map(|it| it.said.content).collect())
    }

    fn events(&self) -> Vec<Event> {
        self.log.0.lock().expect("recorded").clone()
    }

    /// The same session once it was closed and resumed.
    fn resumed(&self) -> Self {
        self.owner.cancel_all_questions();
        let next = Self::new();
        next.owner
            .take_up(LaterLog::read(&self.events()), &next.desk);
        next.log.0.lock().expect("recorded").extend(self.events());
        next
    }
}

fn naming() -> QuestionRequest {
    let mut asked = QuestionRequest::new("What should the table be called?");
    asked.title = Some("Naming".to_owned());
    asked
}

fn answer(text: &str) -> QuestionReply {
    QuestionReply::Answered(text.to_owned())
}

#[tokio::test]
async fn an_answer_is_worth_a_turn_and_names_its_question() {
    let room = Room::new();
    room.ask("q_7", naming()).expect("asked");
    assert!(room.owner.has_waiting());

    room.say("q_7", answer("orders_v2")).expect("answered");

    let told = "The user answered your question q_7, \"What should the table be called?\":\n\n\
                orders_v2";
    assert_eq!(room.told(), (true, vec![told.to_owned()]));
    assert!(!room.owner.has_waiting());
    assert!(room.say("q_7", answer("again")).is_err());
}

#[tokio::test]
async fn a_refusal_is_told_and_is_worth_no_turn() {
    let room = Room::new();
    room.ask("q_7", naming()).expect("asked");

    room.say("q_7", QuestionReply::Declined).expect("declined");

    let told = "The user declined to answer your question q_7, \"What should the table be \
                called?\".";
    assert_eq!(room.told(), (false, vec![told.to_owned()]));
}

#[tokio::test]
async fn an_answer_that_does_not_fit_leaves_it_waiting() {
    let room = Room::new();
    let asked = QuestionRequest::new("which?").with_choices(vec!["one".into()], false);
    room.ask("q_1", asked).expect("asked");

    assert!(room.say("q_1", answer("one")).is_err());
    assert!(room.say("q_1", QuestionReply::Cancelled).is_err());
    assert!(room.owner.has_waiting());
}

#[tokio::test]
async fn the_fourth_is_refused_until_the_owner_says_something() {
    let room = Room::new();
    for id in ["q_1", "q_2", "q_3"] {
        room.ask(id, naming()).expect("asked");
    }
    let refused = room.ask("q_4", naming()).expect_err("a fourth");
    assert_eq!(
        refused.to_string(),
        "Invalid: 3 questions wait for the user already. Go on without the answer, or ask without --later."
    );

    // Taking them back makes no room.
    for id in ["q_1", "q_2", "q_3"] {
        let id = QuestionId::from(id);
        assert_eq!(room.owner.take_back(&id), Some(QuestionOutcome::Withdrawn));
    }
    assert!(room.ask("q_4", naming()).is_err());
    let room = room.resumed();
    assert!(room.ask("q_4", naming()).is_err());

    room.owner.owner_spoke();
    room.ask("q_4", naming()).expect("asked");
}

#[tokio::test]
async fn one_that_was_answered_cannot_be_taken_back() {
    let room = Room::new();
    room.ask("q_1", naming()).expect("asked");
    room.say("q_1", answer("orders")).expect("answered");

    let took = |room: &Room, id: &str| room.owner.take_back(&QuestionId::from(id));
    assert_eq!(took(&room, "q_1"), Some(QuestionOutcome::Answered));
    assert_eq!(took(&room, "q_2"), None);
    assert_eq!(
        took(&room.resumed(), "q_1"),
        Some(QuestionOutcome::Answered)
    );
}

#[tokio::test]
async fn one_that_was_taken_back_cannot_be_answered() {
    let room = Room::new();
    room.ask("q_1", naming()).expect("asked");
    room.owner.take_back(&QuestionId::from("q_1"));

    assert!(room.say("q_1", answer("orders")).is_err());
    assert_eq!(room.told(), (false, Vec::new()));
}

#[tokio::test]
async fn the_end_of_the_call_and_of_the_session_leave_it_waiting() {
    let room = Room::new();
    room.ask("q_1", naming()).expect("asked");
    room.owner.cancel_questions_for_call(&"call_1".into());
    assert!(room.owner.has_waiting());

    let next = room.resumed();
    assert!(room.ask("q_2", naming()).is_err(), "it is over");
    assert!(next.owner.has_waiting());
    next.say("q_1", answer("orders")).expect("answered");
    assert_eq!(next.told().1.len(), 1);
}

#[tokio::test]
async fn an_answer_that_the_model_never_read_is_told_after_a_resume() {
    let room = Room::new();
    room.ask("q_1", naming()).expect("asked");
    room.say("q_1", answer("orders")).expect("answered");

    let next = room.resumed();

    // The owner opened the session again, and says what comes next.
    let (wakes, told) = next.told();
    assert!(!wakes);
    assert!(told[0].ends_with("\n\norders"), "{told:?}");
    assert!(!next.owner.has_waiting());
}

#[tokio::test]
async fn several_are_one_that_waits() {
    let room = Room::new();
    let step = |title: &str| {
        let mut asked = QuestionRequest::new(format!("{title}?"));
        asked.title = Some(title.to_owned());
        QuestionStep::of(asked).expect("a step")
    };
    room.ask(
        "q_1",
        QuestionRequest::of_steps(vec![step("One"), step("Two")]),
    )
    .expect("asked");

    let reply = QuestionReply::AnsweredSteps(vec![Some(answer("yes")), None]);
    room.say("q_1", reply).expect("answered");

    let said = room.desk.mail.take().expect("mail").said.remove(0).said;
    assert_eq!(
        said.content,
        "The user answered your question q_1, \"One, Two\":\n\n[One]\nyes\n\n[Two]\n(not answered)"
    );
    assert_eq!(said.asked, "[One]\nOne?\n\n[Two]\nTwo?");
    assert_eq!(said.name(), "One, Two");
}

#[tokio::test(start_paused = true)]
async fn nobody_there_refuses_it_and_the_owner_said_nothing() {
    let room = Room::new();
    let there = tokio::sync::watch::Sender::default();
    let refuse = || crate::config::OnAskDetached::Refuse;
    room.owner.attended_by(there.subscribe(), Arc::new(refuse));
    room.ask("q_1", naming()).expect("asked");

    while room.owner.has_waiting() {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }

    let said = room.desk.mail.take().expect("mail").said.remove(0).said;
    assert!(said.unattended);
    assert_eq!(
        said.content,
        "Your question q_1, \"What should the table be called?\", has no answer: nobody is there \
         to answer."
    );
}

/// A session is resumed with its questions before it is known who is there.
#[tokio::test(start_paused = true)]
async fn one_from_before_a_resume_waits_no_longer_than_any_other() {
    let room = Room::new();
    room.ask("q_1", naming()).expect("asked");
    let next = room.resumed();
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert!(next.owner.has_waiting());

    let there = tokio::sync::watch::Sender::default();
    let refuse = || crate::config::OnAskDetached::Refuse;
    next.owner.attended_by(there.subscribe(), Arc::new(refuse));
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert!(!next.owner.has_waiting());
}

#[tokio::test(start_paused = true)]
async fn a_run_that_has_no_question_wait_declines_the_ones_from_before() {
    let room = Room::new();
    room.ask("q_1", naming()).expect("asked");
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let mut terms = servo_agent_plugin_sdk::RunTerms::default();
    terms.on_ask = Some(servo_agent_plugin_sdk::OnAsk::Wait);
    room.owner.hold_to(&terms);
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert!(room.owner.has_waiting());

    terms.on_ask = Some(servo_agent_plugin_sdk::OnAsk::Refuse);
    room.owner.hold_to(&terms);
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert!(!room.owner.has_waiting());
}

/// An editor without forms has no way to ask, which is no answer of the owner's.
#[tokio::test]
async fn a_surface_that_cannot_ask_says_nothing_for_the_owner() {
    let room = Room::new();
    room.ask("q_1", naming()).expect("asked");
    room.say("q_1", QuestionReply::Unavailable).expect("taken");
    let said = room.desk.mail.take().expect("mail").said.remove(0).said;
    assert!(said.unattended);
    assert!(said.content.contains("has no answer"), "{}", said.content);
    assert!(servo_agent_plugin_sdk::is_late_answer(&said.content));
}
