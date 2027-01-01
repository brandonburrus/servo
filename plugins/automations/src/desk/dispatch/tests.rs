use jiff::Timestamp;
use servo_agent_plugin_sdk::{
    Answer, Decision, ModelAnswer, RunState, RunStatus, SeenSession, SessionId,
};

use super::{MOST, picked};
use crate::desk::tests::{Office, clock, done};
use crate::state::{Place, Recent};

const ON: &str = "session: { ends: true }";
const DISPATCH: &str = "goes_to: dispatch\n";

fn recent(session: &str) -> Recent {
    Recent {
        session: SessionId::from(session.to_owned()),
        title: "Release notes".to_owned(),
        at: Timestamp::UNIX_EPOCH,
        outcome: None,
        answer: None,
    }
}

/// What a model says that answers yes to the questions named in `yes`.
fn says(yes: &[(&str, Option<f64>)], reason: Option<&str>) -> Decision {
    let answers = yes.iter().map(|(id, sure)| Answer::new(*id, true, *sure));
    let mut answers: Vec<_> = answers.collect();
    answers.push(Answer::new("9", false, None));
    Decision::new(answers, reason.map(str::to_owned), Vec::new())
}

#[test]
fn a_place_is_picked_from_the_answers() {
    let sessions = [recent("sess_1"), recent("sess_2")];
    let place = |yes: &[(&str, Option<f64>)]| picked(&says(yes, None), &sessions);
    let second = Some(Place::Session(SessionId::from("sess_2".to_owned())));
    assert_eq!(place(&[("2", None)]), second);
    assert_eq!(place(&[("1", Some(0.7)), ("2", Some(0.9))]), second);
    assert_eq!(place(&[("nothing", None), ("2", None)]), None);
    assert_eq!(place(&[]), Some(Place::New));
    // It names a session that it was not shown.
    assert_eq!(place(&[("3", None)]), Some(Place::New));
    assert_eq!(place(&[("0", None)]), Some(Place::New));
}

/// Let the session of the owner that is named so end at `at`.
fn ends(office: &Office, id: &str, at: &str) {
    let mut sessions = office.host.sessions.lock().expect("sessions");
    let at = clock(at).timestamp().try_into().expect("a time");
    let seen = SeenSession::new(SessionId::from(id.to_owned()), at);
    sessions.push(seen.with_title(Some(id.to_owned())));
}

/// One that is on, and had a run for the session `one` that is over.
async fn office() -> Office {
    let office = Office::new();
    office.turn_on(ON, DISPATCH, "28 08:00");
    office.tick("28 08:00").await;
    ends(&office, "one", "28 08:03");
    office.answers(says(&[], Some("It is new.")));
    office.tick("28 08:05").await;
    office.host.is(1, done("It was about the timer.", 0));
    office.tick("28 08:06").await;
    office
}

impl Office {
    fn answers(&self, decision: Decision) {
        let answer = ModelAnswer::new(decision).with_cost_micros(500);
        self.host.answers.lock().expect("answers").push(answer);
    }
}

#[tokio::test]
async fn a_model_picks_an_earlier_session_a_new_one_or_none() {
    let office = office().await;
    let log = office.desk.store.read_log("news").expect("a log");
    assert_eq!(log[0].note.as_deref(), Some("picked: It is new."));
    assert_eq!(office.state().day.spent.cost_micros, 500);

    ends(&office, "two", "28 08:08");
    office.answers(says(&[("1", None)], Some("The same timer.")));
    office.tick("28 08:10").await;
    {
        let asked = office.host.asked.lock().expect("asked");
        let state = &asked[1].state;
        assert!(state.contains("It was about the timer."), "{state}");
        assert_eq!(asked[1].questions.len(), 2);
        let sent = office.host.sent.lock().expect("sent");
        assert_eq!(sent[0].0, "sess_1");
        let input = &sent[0].1;
        assert_eq!(input.text, "Read it.");
        assert!(input.beside[0].text.contains("two"), "{:?}", input.beside);
        assert!(input.terms.is_some());
    }
    office.host.is(1, done("", 0));

    ends(&office, "three", "28 08:13");
    office.answers(says(&[("nothing", None)], Some("it is a draft")));
    office.tick("28 08:15").await;
    assert_eq!(office.host.count(), 1);
    assert_eq!(office.log()[2], "ignored: passed over, it is a draft");
    let log = office.desk.store.read_log("news").expect("a log");
    assert_eq!(log[2].cost_micros, 500);
}

#[tokio::test]
async fn without_an_answer_the_run_gets_a_new_session() {
    let office = office().await;
    // Nothing more is there to say, as with a model that cannot be reached.
    ends(&office, "two", "28 08:08");
    office.tick("28 08:10").await;
    assert_eq!(office.host.count(), 2);
    office.host.is(2, done("", 0));
    office.tick("28 08:11").await;
    let log = office.desk.store.read_log("news").expect("a log");
    let note = log[1].note.as_deref().expect("a note");
    assert!(note.contains("there is no model"), "{note}");

    // Neither is it asked without end.
    office
        .desk
        .store
        .change_now(|state| state.automations.get_mut("news").expect("it").day.asked = MOST)
        .expect("changed");
    let before = office.host.asked.lock().expect("asked").len();
    ends(&office, "three", "28 08:13");
    office.tick("28 08:15").await;
    assert_eq!(office.host.asked.lock().expect("asked").len(), before);
    assert_eq!(office.host.count(), 3);
}

#[tokio::test]
async fn a_picked_session_that_waits_for_the_owner_is_left_alone() {
    let office = office().await;
    ends(&office, "two", "28 08:08");
    office.host.is(1, RunStatus::new(RunState::NeedsYou));
    office.answers(says(&[("1", None)], None));
    office.tick("28 08:10").await;
    assert!(office.host.sent.lock().expect("sent").is_empty());
    assert_eq!(office.host.count(), 1);
    assert_eq!(office.entry().line.len(), 1);
    office.host.is(1, done("", 0));
    office.tick("28 08:11").await;
    assert_eq!(office.host.sent.lock().expect("sent").len(), 1);
    assert_eq!(office.host.asked.lock().expect("asked").len(), 2);
}
