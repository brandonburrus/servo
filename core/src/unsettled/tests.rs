use serde_json::{Value, json};
use servo_agent_plugin_sdk::Event;

use super::*;

fn payload(value: Value) -> CommittedPayload {
    serde_json::from_value(value).expect("a payload")
}

/// Every kind of request with an answer that a live session writes for it.
fn requests() -> Vec<(CommittedPayload, CommittedPayload)> {
    let pair = |asked: Value, answered: Value| (payload(asked), payload(answered));
    crate::observation::every_event()
        .into_iter()
        .filter(|event| OwnerRequest::asked(&EventPayload::from(payload(event.clone()))).is_some())
        .map(|asked| {
            let kind = asked["type"].as_str().expect("a type").to_owned();
            let answered = kind.replace(".requested", ".resolved");
            let answered = crate::observation::every_event()
                .into_iter()
                .find(|event| event["type"] == json!(answered))
                .unwrap_or_else(|| panic!("no answer to {kind}"));
            pair(asked, answered)
        })
        .collect()
}

fn log(payloads: Vec<CommittedPayload>) -> Vec<Event> {
    payloads
        .into_iter()
        .zip(1..)
        .map(|(payload, seq)| Event::committed(seq, "2026-12-31T10:00:00.000Z", payload))
        .collect()
}

/// A new kind of request has to be known here, or a resume leaves it open for good.
#[test]
fn every_event_that_asks_is_a_request() {
    let asking: Vec<String> = crate::observation::every_event()
        .iter()
        .filter_map(|event| event["type"].as_str())
        .filter(|kind| kind.ends_with(".requested"))
        .map(str::to_owned)
        .collect();
    let known: Vec<String> = requests()
        .into_iter()
        .map(|(asked, _)| serde_json::to_value(asked).expect("json"))
        .map(|asked| asked["type"].as_str().expect("a type").to_owned())
        .collect();
    assert_eq!(known, asking);
    assert_eq!(known.len(), 5, "{known:?}");
}

#[test]
fn a_request_is_open_until_it_is_answered() {
    for (asked, answered) in requests() {
        let open = log(vec![asked.clone()]);
        assert_eq!(Unsettled::in_log(&open).requests.len(), 1, "{asked:?}");
        let settled = log(vec![asked.clone(), answered]);
        assert!(
            Unsettled::in_log(&settled).requests.is_empty(),
            "{asked:?} was answered"
        );
    }
}

/// What a resume writes for a request that nobody answered answers it, so the next resume
/// finds nothing to do.
#[test]
fn what_closes_a_request_answers_it() {
    for (asked, _) in requests() {
        let mut events = vec![asked.clone()];
        let closing = Unsettled::in_log(&log(events.clone())).closing("nobody was there", false);
        assert_eq!(closing.len(), 1, "{asked:?}");
        events.extend(closing);
        assert!(
            Unsettled::in_log(&log(events)).requests.is_empty(),
            "{asked:?} is still open"
        );
    }
}

/// A question that no call waits for can still be answered by whoever goes on with the
/// session, so a resume leaves it open, and only the end of the session closes it.
#[test]
fn a_question_for_later_can_be_left_open() {
    for (mut asked, _) in requests() {
        let is_question = match &mut asked {
            CommittedPayload::QuestionRequested { later, .. } => {
                *later = true;
                true
            }
            _ => false,
        };
        let events = log(vec![asked]);
        let open = Unsettled::in_log(&events);
        assert_eq!(open.closing("nobody was there", false).len(), 1);
        let left = open.closing("nobody was there", true).len();
        assert_eq!(left, usize::from(!is_question));
    }
}
