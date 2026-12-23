use super::*;

fn read(settings: serde_json::Value) -> Result<Settings> {
    let serde_json::Value::Object(map) = settings else {
        panic!("settings are an object");
    };
    Settings::read(&PluginConfig::new(map))
}

#[test]
fn an_absent_limit_keeps_the_default_cap() {
    assert_eq!(
        read(serde_json::json!({})).unwrap().max_log_bytes,
        DEFAULT_MAX_LOG_BYTES
    );
    assert_eq!(
        read(serde_json::json!({"max_log_bytes": null}))
            .unwrap()
            .max_log_bytes,
        DEFAULT_MAX_LOG_BYTES
    );
}

#[test]
fn a_whole_number_of_bytes_including_zero_is_accepted() {
    for value in [0, 1, 1024, u64::MAX] {
        assert_eq!(
            read(serde_json::json!({"max_log_bytes": value}))
                .unwrap()
                .max_log_bytes,
            value
        );
    }
}

#[test]
fn a_limit_that_is_not_a_whole_non_negative_number_is_refused_by_key() {
    for bad in [
        serde_json::json!(-1),
        serde_json::json!(1.5),
        serde_json::json!("10"),
        serde_json::json!(true),
        serde_json::json!([]),
        serde_json::json!({}),
    ] {
        let error = read(serde_json::json!({"max_log_bytes": bad})).unwrap_err();
        assert!(error.to_string().contains("jobs.max_log_bytes"), "{error}");
    }
}

#[test]
fn an_unknown_setting_stops_registration() {
    let error = read(serde_json::json!({"unknown": 1})).unwrap_err();
    assert!(error.to_string().contains("max_log_bytes"), "{error}");
}
