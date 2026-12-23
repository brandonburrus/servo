use super::*;

fn turn(id: &str) -> TurnId {
    TurnId::from(id)
}

#[test]
fn an_offer_to_an_open_inbox_names_the_turn_and_is_read_in_order() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    assert_eq!(steering.offer("first".to_owned()), Ok(turn("turn_1")));
    assert_eq!(steering.offer("second".to_owned()), Ok(turn("turn_1")));
    assert_eq!(steering.pop().as_deref(), Some("first"));
    assert_eq!(steering.pop().as_deref(), Some("second"));
    assert_eq!(steering.pop(), None);
}

#[test]
fn a_closed_inbox_refuses_an_offer_so_the_caller_queues_it() {
    let steering = Steering::default();
    assert_eq!(
        steering.offer("early".to_owned()),
        Err("early".to_owned()),
        "an inbox no turn has opened takes nothing and gives the input back"
    );
    steering.open(turn("turn_1"));
    assert!(steering.close_if_empty());
    assert_eq!(steering.offer("late".to_owned()), Err("late".to_owned()));
    assert_eq!(steering.pop(), None, "a refused offer left nothing behind");
}

#[test]
fn closing_for_a_final_reply_waits_for_what_is_already_pending() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    steering
        .offer("pending".to_owned())
        .expect("the inbox is open");
    assert!(
        !steering.close_if_empty(),
        "an input already accepted is read before the turn may finish"
    );
    assert_eq!(
        steering.offer("still open".to_owned()),
        Ok(turn("turn_1")),
        "a failed close leaves the inbox open"
    );
    assert_eq!(steering.pop().as_deref(), Some("pending"));
    assert_eq!(steering.pop().as_deref(), Some("still open"));
    assert!(steering.close_if_empty());
}

#[test]
fn closing_hands_back_what_was_never_read_oldest_first() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    steering.offer("one".to_owned()).expect("the inbox is open");
    steering.offer("two".to_owned()).expect("the inbox is open");
    assert_eq!(steering.close(), vec!["one", "two"]);
    assert_eq!(steering.offer("after".to_owned()), Err("after".to_owned()));
}

#[test]
fn closing_twice_finds_nothing_the_second_time() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    steering.offer("one".to_owned()).expect("the inbox is open");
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
    steering
        .offer("stale".to_owned())
        .expect("the inbox is open");
    steering.open(turn("turn_2"));
    assert_eq!(steering.pop(), None);
    assert_eq!(steering.offer("fresh".to_owned()), Ok(turn("turn_2")));
}

#[test]
fn opening_again_for_the_turn_already_open_keeps_what_it_holds() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    steering
        .offer("accepted".to_owned())
        .expect("the inbox is open");
    steering.open(turn("turn_1"));
    assert_eq!(
        steering.pop().as_deref(),
        Some("accepted"),
        "the second opener must not discard what the first accepted"
    );
}

#[test]
fn a_restored_input_is_read_before_the_ones_behind_it() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    steering
        .offer("first".to_owned())
        .expect("the inbox is open");
    steering
        .offer("second".to_owned())
        .expect("the inbox is open");
    let popped = steering.pop().expect("something is waiting");
    steering.restore(popped);
    assert_eq!(steering.close(), vec!["first", "second"]);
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
    assert_eq!(steering.offer("after".to_owned()), Ok(turn("turn_1")));
}
