use std::time::Duration;

use futures::FutureExt as _;
use servo_agent_plugin_sdk::{LimitSource, ModelRef, Pricing, Usage};

use super::accounts::Spent;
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

const FREE: SpendCap = SpendCap::new(None, None, None);

fn requests(limit: u64) -> SpendCap {
    SpendCap::new(Some(limit), None, None)
}

fn tokens(limit: u64) -> SpendCap {
    SpendCap::new(None, Some(limit), None)
}

/// A reply of `input` and `output` tokens from the model `name`.
fn bill(name: &str, input: u64, output: u64) -> Bill {
    Bill {
        model: ModelRef::new("mock", name),
        usage: Usage::new(input, output, None, None),
        cache_ttl: None,
    }
}

/// A dollar for a million tokens of `name`, either way.
fn priced(name: &str, usd: f64) -> PriceTable {
    PriceTable::new().with_model("mock", name, Pricing::per_mtok(usd, usd).expect("a price"))
}

/// A top session, an agent below it, and an agent below that.
fn line() -> (Tree, SessionId, SessionId, SessionId) {
    let tree = Tree::new();
    let (top, agent, below) = (session("top"), session("agent"), session("below"));
    tree.join(&agent, Some(&top), FREE);
    tree.join(&below, Some(&agent), FREE);
    (tree, top, agent, below)
}

/// One whole round of `id`, which no limit is in the way of.
fn ask(tree: &Tree, id: &SessionId, bill: Bill) {
    let request = tree.request(id);
    assert_eq!(tree.reserve(id, None), None);
    request.sent();
    request.answered(bill);
}

fn said(reached: Option<LimitReached>) -> String {
    reached.map_or_else(|| "nothing".to_owned(), |reached| reached.to_string())
}

#[test]
fn what_a_session_used_counts_for_every_one_above_it() {
    let (tree, top, agent, below) = line();
    ask(&tree, &top, bill("m", 0, 0));
    ask(&tree, &agent, bill("m", 0, 0));
    ask(&tree, &below, bill("m", 10, 5));

    let used = |id: &SessionId| (tree.used(id).requests, tree.used(id).tokens);
    assert_eq!(used(&top), (3, 15));
    assert_eq!(used(&agent), (2, 15));
    assert_eq!(used(&below), (1, 15));
    assert_eq!(used(&session("elsewhere")), (0, 0));
}

#[test]
fn what_a_log_held_is_added_once_and_beside_what_was_counted_live() {
    let (tree, top, agent, _) = line();
    ask(&tree, &agent, bill("m", 1, 0));
    let stored = stored(9, vec![bill("m", 3, 1)]);
    tree.restore(&agent, stored.clone());
    tree.restore(&agent, stored);

    assert_eq!(tree.used(&top).requests, 10);
    assert_eq!(tree.used(&top).tokens, 5);
}

#[test]
fn a_loop_of_parents_ends() {
    let tree = Tree::new();
    let (one, two) = (session("one"), session("two"));
    tree.join(&one, Some(&two), FREE);
    tree.join(&two, Some(&one), requests(1));
    ask(&tree, &one, bill("m", 0, 0));

    assert_eq!(tree.used(&two).requests, 1);
    assert_eq!(tree.used(&session("top")).requests, 0);
    assert!(tree.limit_reached(&one).is_some());
}

/// Eight threads that ask in the same moment, over and over, are let through exactly
/// as often as the one limit above them allows.
#[test]
fn sessions_that_ask_at_once_cannot_pass_a_limit_together() {
    const LIMIT: u64 = 100;
    let tree = Tree::new();
    let top = session("top");
    tree.configure(&top, requests(LIMIT), PriceTable::new());
    let start = std::sync::Barrier::new(8);

    let sent: u64 = std::thread::scope(|scope| {
        let asking: Vec<_> = (0..8)
            .map(|number| {
                let (tree, top, start) = (&tree, &top, &start);
                scope.spawn(move || {
                    let agent = session(&format!("agent_{number}"));
                    tree.join(&agent, Some(top), FREE);
                    start.wait();
                    let mut sent = 0;
                    loop {
                        let request = tree.request(&agent);
                        if tree.reserve(&agent, None).is_some() {
                            return sent;
                        }
                        request.sent();
                        sent += 1;
                        request.answered(bill("m", 1, 1));
                    }
                })
            })
            .collect();
        asking
            .into_iter()
            .map(|asking| asking.join().expect("a thread"))
            .sum()
    });

    assert_eq!(sent, LIMIT);
    assert_eq!(tree.used(&top).requests, LIMIT);
}

#[test]
fn a_reserved_request_takes_room_until_it_is_given_back() {
    let (tree, top, agent, below) = line();
    tree.configure(&top, requests(1), PriceTable::new());

    let request = tree.request(&agent);
    assert_eq!(tree.reserve(&agent, None), None);
    assert_eq!(
        said(tree.reserve(&below, None)),
        "1 of 1 requests, the limit on session top above"
    );
    assert_eq!(tree.used(&top).requests, 0, "none was sent");
    drop(request);

    let request = tree.request(&below);
    assert_eq!(tree.reserve(&below, None), None, "it is available again");
    request.sent();
    drop(request);
    assert!(tree.reserve(&agent, None).is_some(), "a sent one is not");
    assert_eq!(tree.used(&top).requests, 1);
}

/// With no plugin to reserve it, a request still counts, once.
#[test]
fn a_request_nothing_reserved_is_counted_when_it_is_sent() {
    let (tree, top, agent, _) = line();
    let request = tree.request(&agent);
    request.sent();
    request.answered(bill("m", 2, 3));
    drop(request);

    assert_eq!((tree.used(&top).requests, tree.used(&top).tokens), (1, 5));
}

/// It counts against every limit above, and the request that waits for its reply is
/// still waiting.
#[test]
fn a_request_beside_the_conversation_leaves_the_open_one_as_it_is() {
    let (tree, top, agent, _) = line();
    let request = tree.request(&agent);
    assert_eq!(tree.reserve(&agent, None), None);
    tree.beside(&agent, bill("m", 2, 3));
    assert_eq!((tree.used(&top).requests, tree.used(&top).tokens), (1, 5));

    request.sent();
    request.answered(bill("m", 1, 1));
    drop(request);
    assert_eq!((tree.used(&top).requests, tree.used(&top).tokens), (2, 7));
}

#[test]
fn an_agents_larger_limit_does_not_lift_the_one_above_it() {
    let tree = Tree::new();
    let (top, agent) = (session("top"), session("agent"));
    tree.configure(&top, requests(2), PriceTable::new());
    tree.join(&agent, Some(&top), requests(9));
    ask(&tree, &agent, bill("m", 1, 1));
    ask(&tree, &agent, bill("m", 1, 1));

    let reached = tree.reserve(&agent, None).expect("the limit above");
    assert_eq!(reached.above.as_ref(), Some(&top));
    assert_eq!(reached.source, LimitSource::Config);
    assert_eq!(
        reached.to_string(),
        "2 of 2 requests, the limit on session top above"
    );
}

#[test]
fn the_reason_names_the_nearest_session_whose_limit_is_reached() {
    let tree = Tree::new();
    let (top, agent, below) = (session("top"), session("agent"), session("below"));
    tree.configure(&top, requests(9), PriceTable::new());
    tree.join(&agent, Some(&top), requests(3));
    tree.join(&below, Some(&agent), requests(2));
    ask(&tree, &agent, bill("m", 0, 0));
    ask(&tree, &below, bill("m", 0, 0));
    assert_eq!(said(tree.limit_reached(&below)), "nothing");
    ask(&tree, &below, bill("m", 0, 0));

    let own = tree.limit_reached(&below).expect("its own");
    assert_eq!(own.source, LimitSource::Given);
    assert_eq!(own.to_string(), "2 of 2 requests");
    assert_eq!(said(tree.limit_reached(&agent)), "3 of 3 requests");
    assert_eq!(said(tree.limit_reached(&top)), "nothing");
    let beside = session("beside");
    tree.join(&beside, Some(&agent), FREE);
    assert_eq!(
        said(tree.limit_reached(&beside)),
        "3 of 3 requests, the limit on session agent above"
    );
    assert_eq!(
        tree.limits(&below)
            .iter()
            .map(|limit| (limit.above.clone(), limit.source == LimitSource::Given))
            .collect::<Vec<_>>(),
        [
            (None, true),
            (Some(agent.clone()), true),
            (Some(top.clone()), false)
        ]
    );
}

/// The estimated input of a request that waits for its reply is as good as used when
/// the next one is judged, and is gone once the reply says what it was.
#[test]
fn a_predicted_request_has_to_fit_beside_the_ones_in_flight() {
    let (tree, top, agent, below) = line();
    tree.configure(&top, tokens(100), PriceTable::new());
    let next = |tokens| Some(Spend::new(1, tokens, 0));

    let request = tree.request(&agent);
    assert_eq!(tree.reserve(&agent, next(60)), None);
    request.sent();
    assert_eq!(
        said(tree.reserve(&below, next(41))),
        "the next request would bring tokens to about 101 of 100, the limit on session top above"
    );
    assert_eq!(tree.reserve(&below, next(40)), None, "it just fits");
    tree.state().accounts.close(&below);
    assert_eq!(
        tree.reserve(&below, None),
        None,
        "without a prediction only what is used up stops it"
    );
    tree.state().accounts.close(&below);

    request.answered(bill("m", 10, 5));
    assert_eq!(tree.reserve(&below, next(85)), None);
}

#[test]
fn a_predicted_cost_is_judged_in_exact_units() {
    let tree = Tree::new();
    let top = session("top");
    let dollar = 1_000_000_000_000;
    tree.configure(
        &top,
        SpendCap::new(None, None, Some(dollar)),
        priced("m", 1.0),
    );
    // Ten dimes are a dollar, which floats do not add up to.
    for _ in 0..9 {
        ask(&tree, &top, bill("m", 60_000, 40_000));
    }
    let next = |cost| Some(Spend::new(1, 0, cost));
    assert_eq!(
        said(tree.reserve(&top, next(dollar / 10 + 1))),
        "the next request would bring cost to about $1.00 of $1.00"
    );
    ask(&tree, &top, bill("m", 100_000, 0));

    assert_eq!(said(tree.limit_reached(&top)), "$1.00 of $1.00");
    assert_eq!(tree.used(&top).cost_micros, Some(1_000_000));
}

#[test]
fn a_model_with_no_price_leaves_the_cost_unknown_up_to_the_top() {
    let (tree, top, agent, below) = line();
    tree.configure(&top, FREE, priced("m", 1.0));
    assert_eq!(tree.used(&top).cost_micros, None, "nothing has replied yet");
    ask(&tree, &below, bill("m", 1_000_000, 0));
    assert_eq!(tree.used(&top).cost_micros, Some(1_000_000));
    ask(&tree, &agent, bill("other", 5, 5));
    ask(&tree, &agent, bill("silent", 0, 0));

    assert_eq!(tree.used(&top).cost_micros, None);
    assert_eq!(tree.used(&agent).cost_micros, None);
    assert_eq!(tree.used(&below).cost_micros, Some(1_000_000));
}

/// A reload can bring a price for what was already spent, by the session and by the
/// agents below it whose own config had none.
#[test]
fn new_prices_apply_to_what_was_already_spent() {
    let (tree, top, agent, below) = line();
    tree.configure(&top, FREE, PriceTable::new());
    tree.configure(&agent, FREE, priced("m", 5.0));
    for id in [&top, &agent, &below] {
        ask(&tree, id, bill("m", 1_000_000, 0));
    }
    assert_eq!(tree.used(&top).cost_micros, None);
    assert_eq!(tree.used(&agent).cost_micros, Some(10_000_000));

    tree.configure(&top, FREE, priced("m", 2.0));

    let used = tree.used(&top);
    assert_eq!(
        used.cost_micros,
        Some(12_000_000),
        "an agent keeps the price of its own config"
    );
    assert_eq!((used.requests, used.tokens), (3, 3_000_000));
}

#[test]
fn raising_a_limit_lets_the_sessions_below_go_on() {
    let (tree, top, agent, _) = line();
    tree.configure(&top, requests(1), PriceTable::new());
    ask(&tree, &agent, bill("m", 1, 1));
    assert!(tree.limit_reached(&agent).is_some());

    tree.configure(&top, requests(2), PriceTable::new());
    assert_eq!(tree.limit_reached(&agent), None);
    tree.configure(&top, FREE, PriceTable::new());
    assert!(tree.limits(&agent).is_empty());
}

#[test]
fn a_session_a_log_names_is_unread_until_it_is_restored() {
    let (tree, top, agent, _) = line();
    let (old, older) = (session("old"), session("older"));
    tree.found(&old, &agent, requests(4));
    let named = std::slice::from_ref(&old);
    assert_eq!(tree.unread(&top), named);
    assert_eq!(tree.unread(&agent), named);
    assert!(tree.unread(&session("below")).is_empty());
    assert_eq!(tree.limits(&old)[0].cap, requests(4), "its limit is known");

    tree.restore(&old, History::default());
    tree.found(&older, &old, FREE);
    // Named again by the same log, which is read each time its session is opened.
    tree.found(&old, &agent, requests(4));
    assert_eq!(tree.unread(&top), [older]);
}

/// A dollar, in the unit a cost is kept in.
const DOLLAR: u128 = 1_000_000_000_000;

fn stored(requests: u64, bills: Vec<Bill>) -> History {
    History {
        before: Spent { requests, bills },
        ..History::default()
    }
}

/// What the top session and an old agent had used is in their logs, and the agent's is
/// read after the run began.
#[test]
fn what_was_used_before_the_run_counts_for_the_config_and_not_for_the_run() {
    let (tree, top, agent, _) = line();
    let old = session("old");
    tree.restore(&top, stored(4, vec![bill("m", 40, 0)]));
    tree.found(&old, &top, FREE);
    tree.limit_run(&top, SpendCap::new(Some(2), Some(20), None));
    ask(&tree, &top, bill("m", 5, 5));
    tree.restore(&old, stored(3, vec![bill("m", 30, 0)]));

    assert_eq!(said(tree.limit_reached(&top)), "nothing");
    assert_eq!(tree.used(&top).requests, 8, "all of it is still told");
    ask(&tree, &agent, bill("m", 1, 0));
    assert_eq!(
        said(tree.limit_reached(&top)),
        "2 of 2 requests, the limit on this run"
    );

    tree.limit_run(&top, FREE);
    tree.configure(&top, requests(9), PriceTable::new());
    assert_eq!(said(tree.limit_reached(&top)), "9 of 9 requests");
}

#[test]
fn what_agents_spend_counts_for_the_run_and_stops_each_of_them_in_its_words() {
    let (tree, top, agent, below) = line();
    tree.limit_run(&top, SpendCap::new(None, None, Some(DOLLAR)));
    tree.configure(&top, FREE, priced("m", 1.0));
    ask(&tree, &agent, bill("m", 600_000, 0));
    ask(&tree, &below, bill("m", 0, 400_000));

    for id in [&top, &agent, &below] {
        assert_eq!(
            said(tree.reserve(id, None)),
            "$1.00 of $1.00, the limit on this run"
        );
    }
    let reached = tree.limit_reached(&below).expect("the run's");
    assert_eq!(reached.above, Some(top));
}

/// A request that waits for its reply, and one that is about to be sent, are the run's
/// own, and what the log held is not in the way of either.
#[test]
fn a_predicted_request_has_to_fit_what_the_run_has_left() {
    let (tree, top, agent, below) = line();
    tree.restore(&top, stored(9, vec![bill("m", 5_000, 0)]));
    tree.limit_run(&top, tokens(100));
    let next = |tokens| Some(Spend::new(1, tokens, 0));

    let request = tree.request(&agent);
    assert_eq!(tree.reserve(&agent, next(60)), None);
    request.sent();
    assert_eq!(
        said(tree.reserve(&below, next(41))),
        "the next request would bring tokens to about 101 of 100, the limit on this run"
    );
    assert_eq!(tree.reserve(&below, next(40)), None, "it just fits");
}

#[test]
fn a_reserved_request_takes_room_in_the_run_until_it_is_given_back() {
    let (tree, top, agent, below) = line();
    tree.limit_run(&top, requests(1));

    let request = tree.request(&agent);
    assert_eq!(tree.reserve(&agent, None), None);
    assert_eq!(
        said(tree.reserve(&below, None)),
        "1 of 1 requests, the limit on this run"
    );
    drop(request);
    assert_eq!(tree.reserve(&below, None), None);
}

/// Prices can come with a reload, after both a log and a live reply were counted.
#[test]
fn new_prices_apply_to_the_run_only_for_what_it_spent() {
    let (tree, top, agent, _) = line();
    tree.restore(&top, stored(1, vec![bill("m", 1_000_000, 0)]));
    tree.restore(&agent, stored(1, vec![bill("m", 1_000_000, 0)]));
    ask(&tree, &agent, bill("m", 500_000, 0));
    tree.limit_run(&top, SpendCap::new(None, None, Some(2 * DOLLAR)));

    tree.configure(&top, FREE, priced("m", 2.0));
    assert_eq!(tree.used(&top).cost_micros, Some(5_000_000));
    assert_eq!(said(tree.limit_reached(&top)), "nothing", "it spent $1");
    assert_eq!(
        said(tree.reserve(&agent, Some(Spend::new(1, 0, DOLLAR + 1)))),
        "the next request would bring cost to about $2.00 of $2.00, the limit on this run"
    );

    tree.configure(&top, FREE, priced("m", 4.0));
    assert_eq!(
        said(tree.limit_reached(&top)),
        "$2.00 of $2.00, the limit on this run"
    );
    let used = tree.used(&top);
    assert_eq!((used.requests, used.tokens), (3, 2_500_000));
}

#[test]
fn with_a_limit_on_the_run_and_one_in_the_config_the_lower_one_stops_it() {
    for (run, config, said_so) in [
        (2, 9, "2 of 2 requests, the limit on this run"),
        (9, 2, "2 of 2 requests"),
        (2, 2, "2 of 2 requests, the limit on this run"),
    ] {
        let tree = Tree::new();
        let top = session("top");
        tree.configure(&top, requests(config), PriceTable::new());
        tree.limit_run(&top, requests(run));
        ask(&tree, &top, bill("m", 1, 1));
        ask(&tree, &top, bill("m", 1, 1));
        assert_eq!(said(tree.reserve(&top, None)), said_so);
    }
}

#[test]
fn the_limit_on_the_run_is_listed_first_for_the_session_it_is_on() {
    let (tree, top, agent, _) = line();
    tree.join(&top, None, requests(3));
    tree.configure(&top, requests(2), PriceTable::new());
    tree.configure(&agent, requests(5), PriceTable::new());
    tree.limit_run(&top, requests(1));

    let above = Some(top.clone());
    assert_eq!(
        tree.limits(&agent),
        [
            SpendLimit::new(None, false, requests(5)),
            SpendLimit::for_run(above.clone(), requests(1)),
            SpendLimit::new(above.clone(), true, requests(3)),
            SpendLimit::new(above, false, requests(2)),
        ]
    );
    tree.limit_run(&top, FREE);
    assert!(
        tree.limits(&agent)
            .iter()
            .all(|limit| limit.source != LimitSource::Run)
    );
}

fn cost(micros: u64) -> SpendCap {
    SpendCap::cost_micros(Some(micros))
}

#[test]
fn a_chosen_cost_takes_the_place_of_the_configs_and_leaves_its_other_limits() {
    let (tree, top, agent, _) = line();
    let configured = SpendCap::new(Some(7), None, cost(5).cost);
    tree.configure(&top, configured, PriceTable::new());
    assert!(tree.choose_cost(&top, Some(9)));

    let limits = [
        SpendLimit::new(None, false, requests(7)),
        SpendLimit::chosen(None, cost(9)),
    ];
    assert_eq!(tree.limits(&top), limits);
    assert_eq!(tree.limits(&agent)[1].above, Some(top.clone()));
    // A reload reads the config again, which says nothing of what the person chose.
    tree.configure(&top, configured, PriceTable::new());
    assert_eq!(tree.limits(&top), limits);

    assert!(tree.choose_cost(&top, None));
    assert_eq!(
        tree.limits(&top),
        [SpendLimit::new(None, false, requests(7))]
    );
}

#[test]
fn a_chosen_cost_is_written_down_once_and_one_from_the_log_is_not_again() {
    let (tree, top, agent, _) = line();
    tree.configure(&top, FREE, PriceTable::new());
    tree.configure(&agent, FREE, PriceTable::new());
    assert_eq!(tree.take_unrecorded(&top), None);
    assert!(tree.choose_cost(&top, Some(9)));
    assert_eq!(tree.take_unrecorded(&top), Some(Some(9)));
    assert!(tree.choose_cost(&top, Some(9)), "it is held to that");
    assert_eq!(tree.take_unrecorded(&top), None);

    let history = History {
        chosen: Some(Some(4)),
        ..History::default()
    };
    tree.restore(&agent, history);
    assert_eq!(tree.limits(&agent)[0], SpendLimit::chosen(None, cost(4)));
    assert_eq!(tree.take_unrecorded(&agent), None);
}

#[test]
fn with_nothing_that_keeps_limits_no_cost_can_be_chosen() {
    let (tree, top, _, _) = line();
    tree.configure(&top, None, PriceTable::new());
    assert!(!tree.choose_cost(&top, Some(9)));
    assert!(tree.limits(&top).is_empty());
}

#[test]
fn what_is_carried_counts_for_the_session_itself_and_not_above_it() {
    let (tree, top, agent, _) = line();
    tree.carry(&agent, 3, 900, None);
    assert_eq!(
        (tree.used(&agent).requests, tree.used(&agent).tokens),
        (3, 900)
    );
    assert_eq!(
        tree.used(&agent).cost_micros,
        None,
        "nobody knows its price"
    );
    assert_eq!(tree.used(&top).requests, 0);
}
