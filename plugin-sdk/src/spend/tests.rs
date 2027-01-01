use super::*;

const DOLLAR: u128 = 1_000_000_000_000;

fn own(cap: SpendCap) -> SpendLimit {
    SpendLimit::new(None, false, cap)
}

fn said(reached: Option<LimitReached>) -> Option<String> {
    reached.map(|reached| reached.to_string())
}

#[test]
fn a_limit_is_reached_at_the_cap_and_not_before_it() {
    let requests = own(SpendCap::new(Some(1_200), None, None));
    assert_eq!(requests.reached(Spend::new(1_199, 0, 0)), None);
    assert_eq!(
        said(requests.reached(Spend::new(1_200, 0, 0))).as_deref(),
        Some("1,200 of 1,200 requests")
    );
    let tokens = own(SpendCap::new(None, Some(5), None));
    assert_eq!(
        said(tokens.reached(Spend::new(9, 7, 0))).as_deref(),
        Some("7 of 5 tokens")
    );
    let cost = own(SpendCap::new(None, None, Some(DOLLAR)));
    assert_eq!(cost.reached(Spend::new(0, 0, DOLLAR - 1)), None);
    assert_eq!(
        said(cost.reached(Spend::new(0, 0, DOLLAR))).as_deref(),
        Some("$1.00 of $1.00")
    );
}

#[test]
fn with_several_reached_the_first_of_requests_tokens_and_cost_is_named() {
    let all = own(SpendCap::new(Some(1), Some(1), Some(1)));
    let used = Spend::new(5, 5, 5);
    assert_eq!(
        all.reached(used).map(|reached| reached.kind),
        Some(SpendKind::Requests)
    );
    assert_eq!(
        all.exceeded(used, Spend::default())
            .map(|reached| reached.kind),
        Some(SpendKind::Tokens),
        "a request more is not a size"
    );
}

#[test]
fn a_request_has_to_fit_what_is_left_and_may_fill_it() {
    let tokens = own(SpendCap::new(None, Some(20_000), None));
    let used = Spend::new(1, 19_000, 0);
    assert_eq!(tokens.exceeded(used, Spend::new(1, 1_000, 0)), None);
    let over = tokens
        .exceeded(used, Spend::new(1, 1_001, 0))
        .expect("one too many");
    assert!(over.estimated);
    assert_eq!(
        over.to_string(),
        "the next request would bring tokens to about 21,000 of 20,000"
    );
    let cost = own(SpendCap::new(None, None, Some(DOLLAR)));
    assert_eq!(
        said(cost.exceeded(Spend::new(1, 0, DOLLAR / 2), Spend::new(1, 0, DOLLAR))).as_deref(),
        Some("the next request would bring cost to about $1.50 of $1.00")
    );
}

#[test]
fn an_empty_cap_is_never_reached() {
    let none = own(SpendCap::default());
    let top = Spend::new(u64::MAX, u64::MAX, u128::MAX);
    assert_eq!(none.reached(top), None);
    assert_eq!(none.exceeded(top, top), None);
    assert!(none.cap.is_empty());
    assert!(!none.cap.limits_size());
}

#[test]
fn a_limit_above_names_its_session_and_the_sessions_own_does_not() {
    let cap = SpendCap::new(Some(2), None, None);
    let used = Spend::new(2, 0, 0);
    let above = SpendLimit::new(Some(SessionId::from("sess_1")), true, cap)
        .reached(used)
        .expect("reached");
    assert_eq!(above.source, LimitSource::Given);
    assert_eq!(
        above.to_string(),
        "2 of 2 requests, the limit on session sess_1 above"
    );
    assert_eq!(
        said(SpendLimit::new(None, true, cap).reached(used)).as_deref(),
        Some("2 of 2 requests")
    );
}

/// The run is what a person limited, whichever of its sessions asks, so no session is
/// named.
#[test]
fn a_limit_on_a_run_names_the_run_and_never_a_session() {
    let cap = SpendCap::new(Some(3), Some(100), None);
    for above in [None, Some(SessionId::from("sess_1"))] {
        let limit = SpendLimit::for_run(above.clone(), cap);
        assert_eq!(limit.source, LimitSource::Run);
        let reached = limit.reached(Spend::new(3, 0, 0)).expect("reached");
        assert_eq!(reached.source, LimitSource::Run);
        assert_eq!(reached.above, above, "a reader can still tell whose it is");
        assert_eq!(
            reached.to_string(),
            "3 of 3 requests, the limit on this run"
        );
        assert_eq!(
            said(limit.exceeded(Spend::new(0, 90, 0), Spend::new(1, 11, 0))).as_deref(),
            Some("the next request would bring tokens to about 101 of 100, the limit on this run")
        );
    }
}

#[test]
fn a_limit_on_a_run_is_reached_at_the_cap_and_never_when_it_is_empty() {
    let limit = SpendLimit::for_run(None, SpendCap::new(None, None, Some(DOLLAR)));
    assert_eq!(limit.reached(Spend::new(9, 9, DOLLAR - 1)), None);
    assert_eq!(
        said(limit.reached(Spend::new(9, 9, DOLLAR))).as_deref(),
        Some("$1.00 of $1.00, the limit on this run")
    );
    let top = Spend::new(u64::MAX, u64::MAX, u128::MAX);
    assert_eq!(
        SpendLimit::for_run(None, SpendCap::default()).reached(top),
        None
    );
}

#[test]
fn any_other_limit_is_not_one_on_a_run() {
    let limit = own(SpendCap::new(Some(1), None, None));
    assert_ne!(limit.source, LimitSource::Run);
    assert!(
        limit
            .reached(Spend::new(1, 0, 0))
            .is_some_and(|reached| reached.source != LimitSource::Run)
    );
}

#[test]
fn limits_on_an_agent_become_a_cap_in_exact_units() {
    let limits = SpendLimits::default()
        .with_requests(Some(3))
        .with_cost_micros(Some(1_500_000));
    let cap = SpendCap::from(limits);
    assert_eq!(cap, SpendCap::new(Some(3), None, Some(DOLLAR * 3 / 2)));
    assert!(cap.limits_size());
    assert!(!SpendCap::new(Some(3), None, None).limits_size());
    assert!(SpendCap::from(SpendLimits::default()).is_empty());
    let top = SpendCap::from(SpendLimits::default().with_cost_micros(Some(u64::MAX)));
    assert_eq!(top.cost, Some(u128::from(u64::MAX) * 1_000_000));
}

#[test]
fn spending_adds_up_without_wrapping() {
    let mut spent = Spend::new(1, 2, 3);
    spent += Spend::new(10, 20, 30);
    assert_eq!(spent, Spend::new(11, 22, 33));
    spent += Spend::new(u64::MAX, u64::MAX, u128::MAX);
    assert_eq!(spent, Spend::new(u64::MAX, u64::MAX, u128::MAX));
    assert_eq!(spent.cost_micros(), u64::MAX);
}

#[test]
fn a_cost_in_micros_is_the_nearest_one() {
    assert_eq!(Spend::new(0, 0, 499_999).cost_micros(), 0);
    assert_eq!(Spend::new(0, 0, 500_000).cost_micros(), 1);
    assert_eq!(Spend::new(0, 0, DOLLAR).cost_micros(), 1_000_000);
}
