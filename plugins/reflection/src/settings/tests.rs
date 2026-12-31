use serde_json::json;

use super::*;

fn read(value: serde_json::Value) -> Result<Settings> {
    let serde_json::Value::Object(value) = value else {
        panic!("{value}");
    };
    Settings::read(&PluginConfig::new(value))
}

#[test]
fn what_is_not_set_is_as_the_page_says() {
    let settings = read(json!({})).unwrap();
    let hours = |hours: u64| Duration::from_secs(hours * 60 * 60);
    assert_eq!(
        (settings.auto, settings.idle, settings.day_micros),
        (false, hours(3), 1_000_000)
    );
    assert_eq!(settings.every, Duration::from_secs(30 * 60));
    assert_eq!(settings.model, None);
}

#[test]
fn what_makes_no_sense_is_refused() {
    let whole = json!({
        "auto": true, "model": "mine/small", "every_minutes": 1440, "idle_hours": 1,
        "day_cost": 0.25,
    });
    let settings = read(whole).unwrap();
    assert_eq!(
        (settings.day_micros, settings.model.as_deref()),
        (250_000, Some("mine/small"))
    );
    for (wrong, says) in [
        (json!({"every_minutes": 0}), "every_minutes"),
        (json!({"every_minutes": 1441}), "1440"),
        (json!({"idle_hours": 169}), "idle_hours"),
        (json!({"day_cost": -1}), "day_cost"),
        (json!({"dayly": 1}), "dayly"),
        (json!({"changes": []}), "names nothing"),
        (json!({"changes": ["plugins"]}), "plugins"),
    ] {
        let error = read(wrong).unwrap_err().to_string();
        assert!(error.contains(says), "{error}");
    }
}
