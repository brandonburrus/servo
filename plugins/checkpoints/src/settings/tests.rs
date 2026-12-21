use super::*;

fn read(settings: serde_json::Value) -> Result<Settings> {
    let serde_json::Value::Object(map) = settings else {
        panic!("settings are an object");
    };
    Settings::read(&PluginConfig::new(map))
}

#[test]
fn nothing_configured_keeps_fifty_restore_points() {
    assert_eq!(read(serde_json::json!({})).unwrap(), Settings::default());
}

#[test]
fn a_configured_history_is_read() {
    assert_eq!(
        read(serde_json::json!({"max_history": 7})).unwrap(),
        Settings {
            max_history: 7,
            ..Settings::default()
        }
    );
}

#[test]
fn the_history_is_a_whole_number_from_one_to_one_thousand() {
    for edge in [1, 1000] {
        assert!(
            read(serde_json::json!({"max_history": edge})).is_ok(),
            "{edge}"
        );
    }
    for bad in [0, 1001, 100_000] {
        let error = read(serde_json::json!({"max_history": bad})).unwrap_err();
        assert!(
            error.to_string().contains("checkpoints.max_history"),
            "{bad}: {error}"
        );
    }
}

#[test]
fn a_wrong_type_is_refused_by_key_name() {
    for bad in [
        serde_json::json!("ten"),
        serde_json::json!(-1),
        serde_json::json!(2.5),
        serde_json::json!(true),
        serde_json::json!(null),
        serde_json::json!([50]),
    ] {
        let result = read(serde_json::json!({"max_history": bad.clone()}));
        // An explicit `null` is the same as the key being absent, which the
        // config layers already treat as unset; everything else is refused.
        if bad.is_null() {
            assert_eq!(result.unwrap(), Settings::default());
            continue;
        }
        let error = result.unwrap_err();
        assert!(
            error.to_string().contains("checkpoints.max_history"),
            "{bad}: {error}"
        );
    }
}

#[test]
fn excluded_patterns_are_read_in_the_order_given() {
    let settings = read(serde_json::json!({"exclude": ["data/", "*.sqlite", " lead"]})).unwrap();
    assert_eq!(settings.exclude, ["data/", "*.sqlite", " lead"]);
}

#[test]
fn no_patterns_is_the_same_as_an_empty_list_or_null() {
    for value in [serde_json::json!([]), serde_json::json!(null)] {
        let settings = read(serde_json::json!({"exclude": value})).unwrap();
        assert_eq!(settings, Settings::default());
    }
    assert!(Settings::default().exclude.is_empty());
}

#[test]
fn a_value_that_is_not_a_list_of_patterns_is_refused_by_key_name() {
    for bad in [
        serde_json::json!("data/"),
        serde_json::json!(3),
        serde_json::json!({"a": 1}),
        serde_json::json!([1]),
        serde_json::json!(["ok", ""]),
        serde_json::json!(["   "]),
        serde_json::json!(["!keep"]),
        serde_json::json!(["# comment"]),
        serde_json::json!(["a\nb"]),
        serde_json::json!(["a\tb"]),
    ] {
        let error = read(serde_json::json!({"exclude": bad.clone()})).unwrap_err();
        assert!(
            error.to_string().contains("checkpoints.exclude"),
            "{bad}: {error}"
        );
    }
}

#[test]
fn an_unknown_key_is_refused_and_the_message_names_the_key_it_has() {
    let error = read(serde_json::json!({"history": 5})).unwrap_err();
    let message = error.to_string();
    assert!(message.contains("history"), "{message}");
    assert!(message.contains("max_history"), "{message}");
}
