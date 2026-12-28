use super::*;
use serde_json::json;

fn read(settings: serde_json::Value) -> Result<Limits> {
    let serde_json::Value::Object(map) = settings else {
        panic!("settings are an object");
    };
    Limits::read(&PluginConfig::new(map))
}

#[test]
fn a_goal_has_limits_without_any_settings() {
    assert_eq!(read(json!({})).expect("read"), Limits::default());
    let one = read(json!({ "limits": { "cost": 0.5 } })).expect("read");
    assert_eq!((one.cost, one.turns), (0.5, 50));
}

#[test]
fn a_limit_that_is_none_is_refused() {
    for (limits, name) in [
        (json!({ "cost": 0 }), "goals.limits.cost"),
        (json!({ "cost": -1 }), "goals.limits.cost"),
        (json!({ "cost": 1e30 }), "goals.limits.cost"),
        (json!({ "turns": 0 }), "goals.limits.turns"),
    ] {
        let error = read(json!({ "limits": limits })).expect_err("refused");
        assert!(error.to_string().contains(name), "{error}");
    }
}

#[test]
fn dollars_are_counted_in_millionths() {
    assert_eq!(micros(5.0), Some(5_000_000));
    assert_eq!(micros(0.1), Some(100_000));
    for wrong in [0.0, -2.0, f64::NAN, f64::INFINITY, 0.000_000_1] {
        assert_eq!(micros(wrong), None, "{wrong}");
    }
}
