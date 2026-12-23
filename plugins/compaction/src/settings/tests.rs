use super::*;

fn read(settings: serde_json::Value) -> Result<Settings> {
    let serde_json::Value::Object(map) = settings else {
        panic!("settings are an object");
    };
    Settings::read(&PluginConfig::new(map))
}

#[test]
fn nothing_configured_means_auto_off_at_ninety_percent_keeping_what_was_said() {
    assert_eq!(
        read(serde_json::json!({})).unwrap(),
        Settings {
            auto: false,
            auto_threshold_percent: 90,
            strategy: Strategy::PerMessage,
        }
    );
}

#[test]
fn every_setting_is_read() {
    let settings = read(serde_json::json!({
        "auto": true, "auto_threshold_percent": 60, "strategy": "full_window"
    }));
    assert_eq!(
        settings.unwrap(),
        Settings {
            auto: true,
            auto_threshold_percent: 60,
            strategy: Strategy::FullWindow,
        }
    );
}

#[test]
fn the_threshold_is_a_percentage_from_one_to_one_hundred() {
    for edge in [1, 100] {
        assert!(read(serde_json::json!({"auto_threshold_percent": edge})).is_ok());
    }
    for bad in [0, 101, 255] {
        let error = read(serde_json::json!({"auto_threshold_percent": bad})).unwrap_err();
        assert!(error.to_string().contains("1 to 100"), "{bad}: {error}");
    }
}

#[test]
fn a_wrong_type_or_an_unknown_key_is_refused() {
    for bad in [
        serde_json::json!({"auto": "yes"}),
        serde_json::json!({"auto_threshold_percent": "80"}),
        serde_json::json!({"auto_threshold_percent": -1}),
        serde_json::json!({"threshold": 80}),
        serde_json::json!({"strategy": "everything"}),
        serde_json::json!({"strategy": "PerMessage"}),
    ] {
        assert!(read(bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn an_unknown_strategy_is_refused_by_name_with_the_ones_there_are() {
    let said = read(serde_json::json!({"strategy": "per_word"}))
        .expect_err("no such strategy")
        .to_string();

    for part in [
        "compaction.strategy",
        "per_word",
        "per_message",
        "full_window",
    ] {
        assert!(said.contains(part), "`{part}` in: {said}");
    }
}
