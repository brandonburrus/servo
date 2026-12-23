use std::time::Duration;

use futures::FutureExt as _;

use super::*;

fn session(name: &str) -> SessionId {
    SessionId::from(name)
}

/// Whether `seat` gets a slot without anyone else moving.
async fn gets_in(seat: &Seat, turnstile: Turnstile) -> bool {
    tokio::time::timeout(Duration::from_millis(20), seat.take(turnstile))
        .await
        .is_ok()
}

#[tokio::test]
async fn slots_are_handed_out_in_the_order_they_were_asked_for() {
    let tree = Tree::new();
    tree.set_slots(1);
    let (first, second, third) = (tree.seat(), tree.seat(), tree.seat());
    first.take(Turnstile::Starting).await;

    let order = Arc::new(Mutex::new(Vec::new()));
    let mut waits = Vec::new();
    for (name, seat) in [("second", second.clone()), ("third", third.clone())] {
        let order = Arc::clone(&order);
        waits.push(tokio::spawn(async move {
            seat.take(Turnstile::Starting).await;
            order.lock().expect("order").push(name);
            seat.release();
        }));
        tokio::task::yield_now().await;
    }
    first.release();
    for wait in waits {
        wait.await.expect("a wait");
    }

    assert_eq!(*order.lock().expect("order"), ["second", "third"]);
}

#[tokio::test]
async fn one_that_comes_back_goes_ahead_of_one_that_has_not_started() {
    let tree = Tree::new();
    tree.set_slots(1);
    let (working, waiting, fresh) = (tree.seat(), tree.seat(), tree.seat());
    waiting.take(Turnstile::Starting).await;
    waiting.release();
    working.take(Turnstile::Starting).await;

    let mut starting = Box::pin(fresh.take(Turnstile::Starting));
    assert!(starting.as_mut().now_or_never().is_none());
    let mut returning = Box::pin(waiting.take(Turnstile::Returning));
    assert!(returning.as_mut().now_or_never().is_none());
    working.release();

    assert!(returning.as_mut().now_or_never().is_some());
    assert!(starting.as_mut().now_or_never().is_none());
}

#[tokio::test]
async fn taking_a_slot_twice_holds_one() {
    let tree = Tree::new();
    tree.set_slots(2);
    let (one, other) = (tree.seat(), tree.seat());
    one.take(Turnstile::Starting).await;
    one.take(Turnstile::Returning).await;

    assert!(gets_in(&other, Turnstile::Starting).await);
}

#[tokio::test]
async fn a_wait_that_is_dropped_leaves_no_slot_behind() {
    let tree = Tree::new();
    tree.set_slots(1);
    let (holder, quitter, next) = (tree.seat(), tree.seat(), tree.seat());
    holder.take(Turnstile::Starting).await;
    // Given up before it was granted, and given up with the grant in hand.
    assert!(!gets_in(&quitter, Turnstile::Starting).await);
    let mut granted = Box::pin(quitter.take(Turnstile::Starting));
    assert!(granted.as_mut().now_or_never().is_none());
    holder.release();
    drop(granted);

    assert!(gets_in(&next, Turnstile::Starting).await);
}

#[tokio::test]
async fn raising_the_slots_lets_the_queue_move_and_none_is_never_the_limit() {
    let tree = Tree::new();
    tree.set_slots(0);
    let (one, two) = (tree.seat(), tree.seat());
    assert!(
        gets_in(&one, Turnstile::Starting).await,
        "at least one works"
    );
    let mut waiting = Box::pin(two.take(Turnstile::Starting));
    assert!(waiting.as_mut().now_or_never().is_none());
    tree.set_slots(2);

    assert!(waiting.as_mut().now_or_never().is_some());
}

#[tokio::test]
async fn an_agent_that_ends_is_counted_no_more_and_frees_its_slot() {
    let tree = Tree::new();
    tree.set_slots(1);
    let (one, two) = (tree.seat(), tree.seat());
    one.stands(AgentState::Queued);
    two.stands(AgentState::Queued);
    one.take(Turnstile::Starting).await;
    one.stands(AgentState::Running);
    assert_eq!(tree.load(), AgentLoad::new(1, 1));

    one.stands(AgentState::Finished);

    assert_eq!(tree.load(), AgentLoad::new(0, 1));
    assert!(gets_in(&two, Turnstile::Starting).await);
}

#[test]
fn what_a_session_used_counts_for_every_one_above_it() {
    let tree = Tree::new();
    let (top, agent, below) = (session("top"), session("agent"), session("below"));
    tree.join(&top, None);
    tree.join(&agent, Some(&top));
    tree.join(&below, Some(&agent));
    for id in [&top, &agent, &below] {
        tree.note_request(id);
    }
    let mut usage = Usage::default();
    usage.input_tokens = 10;
    usage.output_tokens = 5;
    tree.note_reply(&below, usage);

    let used = |requests, tokens| Used { requests, tokens };
    assert_eq!(tree.used(&top), used(3, 15));
    assert_eq!(tree.used(&agent), used(2, 15));
    assert_eq!(tree.used(&below), used(1, 15));
    assert_eq!(tree.used(&session("elsewhere")), used(0, 0));
}

#[test]
fn what_a_log_held_is_added_once_and_beside_what_was_counted_live() {
    let tree = Tree::new();
    let (top, agent) = (session("top"), session("agent"));
    tree.join(&agent, Some(&top));
    tree.note_request(&agent);
    assert!(!tree.counts(&agent));
    let stored = Used {
        requests: 9,
        tokens: 4,
    };
    tree.restore(&agent, stored);
    tree.restore(&agent, stored);

    assert!(tree.counts(&agent));
    assert_eq!(tree.used(&top).requests, 10);
    assert_eq!(tree.used(&top).tokens, 4);
}

#[test]
fn a_loop_of_parents_ends() {
    let tree = Tree::new();
    let (one, two) = (session("one"), session("two"));
    tree.join(&one, Some(&two));
    tree.join(&two, Some(&one));
    tree.note_request(&one);

    assert_eq!(tree.used(&two).requests, 1);
    assert_eq!(tree.used(&session("top")).requests, 0);
}
