use serde_json::json;

use super::*;

#[test]
fn every_limit_is_read_and_cost_is_kept_in_millionths() {
    let limits = read(
        "agents.limits",
        &json!({"requests": 40, "tokens": 200_000, "cost": 1.5}),
    )
    .unwrap();
    assert_eq!(limits.requests, Some(40));
    assert_eq!(limits.tokens, Some(200_000));
    assert_eq!(limits.cost_micros, Some(1_500_000));
}

#[test]
fn a_limit_left_out_or_null_is_no_limit() {
    let limits = read("limits", &json!({"requests": null, "cost": 2})).unwrap();
    assert_eq!(limits.requests, None);
    assert_eq!(limits.tokens, None);
    assert_eq!(limits.cost_micros, Some(2_000_000));
    assert!(read("limits", &json!({})).unwrap().is_empty());
}

#[test]
fn what_is_not_a_limit_is_refused_by_key_and_value() {
    for (value, said) in [
        (
            json!([5]),
            "limits is [5], which is not an object of limits",
        ),
        (
            json!({"requests": 0}),
            "limits.requests is 0, which is not a limit; use a whole number of at least 1",
        ),
        (
            json!({"tokens": 1.5}),
            "limits.tokens is 1.5, which is not a limit; use a whole number of at least 1",
        ),
        (
            json!({"cost": "2"}),
            "limits.cost is \"2\", which is not a limit; use a number above 0",
        ),
        (
            json!({"cost": 0}),
            "limits.cost is 0, which is not a limit; use a number above 0",
        ),
        (
            json!({"turns": 3}),
            "limits.turns is not a limit an agent has; the limits are requests, tokens, and cost",
        ),
    ] {
        assert_eq!(read("limits", &value).unwrap_err(), said);
    }
}

#[test]
fn an_amount_too_small_to_count_is_not_a_limit_of_nothing() {
    assert_eq!(micros(0.000_000_1), Some(1));
    assert_eq!(micros(1e300), Some(u64::MAX));
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(micros(bad), None, "{bad}");
    }
}
