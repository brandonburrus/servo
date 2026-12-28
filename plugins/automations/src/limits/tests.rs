use std::time::Duration;

use serde_json::{Value, json};

use super::{Limits, dollars};

fn read(value: Value) -> Result<Limits, String> {
    Limits::read(&value)
}

#[test]
fn what_is_left_out_has_its_default() {
    let limits = read(json!({ "cost": 0.5, "time": "20m" })).expect("limits");
    assert_eq!(
        limits,
        Limits {
            cost_micros: 500_000,
            time: Duration::from_secs(20 * 60),
            ..Limits::default()
        }
    );
    assert_eq!(read(json!({})), Ok(Limits::default()));
}

#[test]
fn a_bad_limit_is_named() {
    for (value, expected) in [
        (json!(3), "limits must be a mapping"),
        (json!({ "cost": 0 }), "limits.cost is 0"),
        (json!({ "cost": null }), "limits.cost is null"),
        (json!({ "day_runs": 1.5 }), "limits.day_runs is 1.5"),
        (json!({ "time": 60 }), "limits.time is 60"),
        (json!({ "requests": 4 }), "limits.requests is not a limit"),
        (
            json!({ "cost": 11 }),
            "limits.cost is $11.00 and limits.day_cost is $10.00",
        ),
        (json!({ "tokens": 10 }), "needs limits.day_tokens"),
        (json!({ "day_tokens": 10 }), "needs limits.tokens"),
        (
            json!({ "tokens": 11, "day_tokens": 10 }),
            "no run could start",
        ),
    ] {
        let error = read(value.clone()).expect_err("not limits");
        assert!(error.contains(expected), "{value}: {error}");
    }
}

#[test]
fn a_run_is_held_to_tokens_when_its_model_has_no_price() {
    let limits = read(json!({ "tokens": 10, "day_tokens": 20 })).expect("limits");
    assert_eq!(limits.of_a_run(false).cost_micros, None);
    assert_eq!(limits.of_a_run(false).tokens, Some(10));
    assert_eq!(limits.of_a_run(true).cost_micros, Some(2_000_000));
}

#[test]
fn an_amount_has_two_places() {
    assert_eq!(dollars(0), "$0.00");
    assert_eq!(dollars(4_000), "less than $0.01");
    assert_eq!(dollars(12_345_678), "$12.35");
}
