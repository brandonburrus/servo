use super::*;

#[test]
fn a_full_row_round_trips() {
    let row = PickItem::new("Opus")
        .with_detail("the big one")
        .with_trailing("anthropic/opus");

    let wire = serde_json::to_value(&row).unwrap();

    assert_eq!(
        wire,
        serde_json::json!({
            "label": "Opus",
            "detail": "the big one",
            "trailing": "anthropic/opus",
        })
    );
    assert_eq!(serde_json::from_value::<PickItem>(wire).unwrap(), row);
}

#[test]
fn a_row_without_a_label_is_refused() {
    let wire = serde_json::json!({"detail": null, "trailing": null});

    let error = serde_json::from_value::<PickItem>(wire).unwrap_err();

    assert!(error.to_string().contains("label"), "{error}");
}

#[test]
fn a_row_with_only_a_label_round_trips() {
    let row = PickItem::new("");

    let text = serde_json::to_string(&row).unwrap();

    assert_eq!(serde_json::from_str::<PickItem>(&text).unwrap(), row);
}
