use super::*;

fn said(text: &str) -> Accepted {
    Accepted::plain(Input::new(text))
}

fn turn(id: &str) -> TurnId {
    TurnId::from(id)
}

/// Offer `input` to a session whose log takes everything.
fn offer(steering: &Steering, input: Accepted) -> Result<TurnId, NotTaken> {
    steering.offer(input, |_, _| Ok(()))
}

/// Read the next input, as the turn does when nothing comes between.
fn read(steering: &Steering) -> Option<Accepted> {
    let listed = steering.next()?.queue_id;
    steering.read(listed.as_ref())
}

/// `text`, listed as `id`.
fn listed(text: &str, id: &str) -> Accepted {
    Accepted {
        queue_id: Some(QueueId::new(id)),
        ..said(text)
    }
}

#[test]
fn an_offer_to_an_open_inbox_names_the_turn_and_is_read_in_order() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    assert_eq!(offer(&steering, said("first")), Ok(turn("turn_1")));
    assert_eq!(offer(&steering, said("second")), Ok(turn("turn_1")));
    assert_eq!(read(&steering), Some(said("first")));
    assert_eq!(read(&steering), Some(said("second")));
    assert_eq!(read(&steering), None);
}

#[test]
fn a_closed_inbox_refuses_an_offer_so_the_caller_queues_it() {
    let steering = Steering::default();
    assert_eq!(
        offer(&steering, said("early")),
        Err(NotTaken::Shut(Box::new(said("early")))),
        "an inbox no turn has opened takes nothing and gives the input back"
    );
    steering.open(turn("turn_1"));
    assert!(steering.close_if_empty());
    assert_eq!(
        offer(&steering, said("late")),
        Err(NotTaken::Shut(Box::new(said("late"))))
    );
    assert_eq!(read(&steering), None, "a refused offer left nothing behind");
}

#[test]
fn closing_for_a_final_reply_waits_for_what_is_already_pending() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    offer(&steering, said("pending")).expect("the inbox is open");
    assert!(
        !steering.close_if_empty(),
        "an input already accepted is read before the turn may finish"
    );
    assert_eq!(
        offer(&steering, said("still open")),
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
    offer(&steering, said("one")).expect("the inbox is open");
    offer(&steering, said("two")).expect("the inbox is open");
    assert_eq!(steering.close(), vec![said("one"), said("two")]);
    assert_eq!(
        offer(&steering, said("after")),
        Err(NotTaken::Shut(Box::new(said("after"))))
    );
}

/// A turn that is over reads nothing more, and what it did not read can still be taken
/// back until the actor has it.
#[test]
fn an_inbox_that_was_shut_takes_nothing_and_keeps_what_was_never_read() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    for (text, id) in [("one", "queue_1"), ("two", "queue_2")] {
        offer(&steering, listed(text, id)).expect("the inbox is open");
    }
    steering.shut();
    assert!(!steering.is_open());
    assert_eq!(
        offer(&steering, said("after")),
        Err(NotTaken::Shut(Box::new(said("after"))))
    );
    let taken = steering.withdraw(&QueueId::new("queue_1"), Withdrawal::Taken);
    assert_eq!(taken, Some(listed("one", "queue_1")));
    steering.shut();
    assert_eq!(steering.close(), vec![listed("two", "queue_2")]);
    assert_eq!(steering.close(), Vec::new());
}

#[test]
fn closing_twice_finds_nothing_the_second_time() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    offer(&steering, said("one")).expect("the inbox is open");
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
    offer(&steering, said("stale")).expect("the inbox is open");
    steering.open(turn("turn_2"));
    assert_eq!(read(&steering), None);
    assert_eq!(offer(&steering, said("fresh")), Ok(turn("turn_2")));
}

#[test]
fn opening_again_for_the_turn_already_open_keeps_what_it_holds() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    offer(&steering, said("accepted")).expect("the inbox is open");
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
    let typed = 4..6;
    let expand = vec![typed];
    let first = || Accepted::plain(Input::new("see @a").with_expand(expand.clone()));
    offer(&steering, first()).expect("the inbox is open");
    offer(&steering, said("second")).expect("the inbox is open");
    let names = Names {
        expand: expand.clone(),
        excerpts: Vec::new(),
        elsewhere: None,
    };
    let next = Next {
        text: "see @a".to_owned(),
        typed: "see @a".to_owned(),
        names,
        from: None,
        queue_id: None,
    };
    assert_eq!(steering.next(), Some(next.clone()));
    assert_eq!(steering.next(), Some(next));
    assert_eq!(steering.close(), vec![first(), said("second")]);
}

#[test]
fn an_input_taken_back_since_the_turn_looked_is_not_read() {
    let steering = Steering::default();
    steering.open(turn("turn_1"));
    for (text, id) in [("first", "queue_1"), ("second", "queue_2")] {
        offer(&steering, listed(text, id)).expect("the inbox is open");
    }
    let Next {
        text, queue_id: id, ..
    } = steering.next().expect("something waits");
    assert_eq!(text, "first");
    let taken = steering.withdraw(&QueueId::new("queue_1"), Withdrawal::Taken);
    assert_eq!(taken, Some(listed("first", "queue_1")));
    assert_eq!(steering.read(id.as_ref()), None, "it is not the next one");
    assert_eq!(read(&steering), Some(listed("second", "queue_2")));
    let gone = steering.withdraw(&QueueId::new("queue_2"), Withdrawal::Taken);
    assert_eq!(gone, None);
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
    assert_eq!(offer(&steering, said("after")), Ok(turn("turn_1")));
}
