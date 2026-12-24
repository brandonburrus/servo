use super::*;

fn said(text: &str) -> Accepted {
    Accepted::plain(Input::new(text))
}

fn turn(id: &str) -> TurnId {
    TurnId::from(id)
}

/// Read the next input, as the turn does when nothing comes between.
fn read(steering: &Steering) -> Option<Accepted> {
    let (_, listed) = steering.next()?;
    steering.read(listed.as_ref())
}

/// `text`, listed as `id`.
fn listed(text: &str, id: &str) -> Accepted {
    Accepted {
        listed: Some(QueueId::new(id)),
        ..said(text)
    }
}

#[test]
fn an_offer_to_an_open_inbox_names_the_turn_and_is_read_in_order() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    assert_eq!(steering.offer(said("first")), Ok(turn("turn_1")));
    assert_eq!(steering.offer(said("second")), Ok(turn("turn_1")));
    assert_eq!(read(&steering), Some(said("first")));
    assert_eq!(read(&steering), Some(said("second")));
    assert_eq!(read(&steering), None);
}

#[test]
fn a_closed_inbox_refuses_an_offer_so_the_caller_queues_it() {
    let steering = Steering::default();
    assert_eq!(
        steering.offer(said("early")),
        Err(said("early")),
        "an inbox no turn has opened takes nothing and gives the input back"
    );
    steering.open(turn("turn_1"));
    assert!(steering.close_if_empty());
    assert_eq!(steering.offer(said("late")), Err(said("late")));
    assert_eq!(read(&steering), None, "a refused offer left nothing behind");
}

#[test]
fn closing_for_a_final_reply_waits_for_what_is_already_pending() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    steering.offer(said("pending")).expect("the inbox is open");
    assert!(
        !steering.close_if_empty(),
        "an input already accepted is read before the turn may finish"
    );
    assert_eq!(
        steering.offer(said("still open")),
        Ok(turn("turn_1")),
        "a failed close leaves the inbox open"
    );
    assert_eq!(read(&steering), Some(said("pending")));
    assert_eq!(read(&steering), Some(said("still open")));
    assert!(steering.close_if_empty());
}

#[test]
fn closing_hands_back_what_was_never_read_oldest_first() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    steering.offer(said("one")).expect("the inbox is open");
    steering.offer(said("two")).expect("the inbox is open");
    assert_eq!(steering.close(), vec![said("one"), said("two")]);
    assert_eq!(steering.offer(said("after")), Err(said("after")));
}

#[test]
fn closing_twice_finds_nothing_the_second_time() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    steering.offer(said("one")).expect("the inbox is open");
    assert_eq!(steering.close().len(), 1);
    assert!(steering.close().is_empty());
    assert!(
        Steering::default().close().is_empty(),
        "an inbox that never opened has nothing to give back"
    );
}

#[test]
fn opening_for_a_new_turn_drops_what_the_last_one_left() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    steering.offer(said("stale")).expect("the inbox is open");
    steering.open(turn("turn_2"));
    assert_eq!(read(&steering), None);
    assert_eq!(steering.offer(said("fresh")), Ok(turn("turn_2")));
}

#[test]
fn opening_again_for_the_turn_already_open_keeps_what_it_holds() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    steering.offer(said("accepted")).expect("the inbox is open");
    steering.open(turn("turn_1"));
    assert_eq!(
        read(&steering),
        Some(said("accepted")),
        "the second opener must not discard what the first accepted"
    );
}

/// Looking at an input does not take it, so a turn that is stopped before it reads it
/// leaves it where it was.
#[test]
fn an_input_waits_until_it_is_read() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    steering.offer(said("first")).expect("the inbox is open");
    steering.offer(said("second")).expect("the inbox is open");
    assert_eq!(steering.next(), Some(("first".to_owned(), None)));
    assert_eq!(steering.next(), Some(("first".to_owned(), None)));
    assert_eq!(steering.close(), vec![said("first"), said("second")]);
}

#[test]
fn an_input_taken_back_since_the_turn_looked_is_not_read() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    for (text, id) in [("first", "queue_1"), ("second", "queue_2")] {
        steering.offer(listed(text, id)).expect("the inbox is open");
    }
    let (text, id) = steering.next().expect("something waits");
    assert_eq!(text, "first");
    let taken = steering.take(&QueueId::new("queue_1"));
    assert_eq!(taken, Some(listed("first", "queue_1")));
    assert_eq!(steering.read(id.as_ref()), None, "it is not the next one");
    assert_eq!(read(&steering), Some(listed("second", "queue_2")));
    assert_eq!(steering.take(&QueueId::new("queue_2")), None);
}

#[test]
fn a_poisoned_lock_does_not_stop_a_session_taking_input() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    let poisoner = steering.clone();
    let _ = std::thread::spawn(move || {
        let _guard = poisoner.inbox.lock().unwrap();
        panic!("a turn unwound holding the inbox");
    })
    .join();
    assert_eq!(steering.offer(said("after")), Ok(turn("turn_1")));
}
