use serde_json::json;

use super::*;

fn model(name: &str, effort: Option<&str>, levels: &[&str]) -> ModelState {
    let reasoning = json!({"effort": effort, "supported": levels});
    serde_json::from_value(json!({"name": name, "reasoning": reasoning})).expect("a model")
}

fn offers() -> ModelOffers {
    serde_json::from_value(json!({
        "current": "a/one", "conversation_tokens": 0,
        "providers": [
            {"name": "a", "display_name": "Alpha", "state": {"is": "listed"}, "models": [
                {"id": "one", "display_name": "One"},
                {"id": "off", "unusable": "no_tools"},
                {"id": "judge", "decides": true},
            ]},
            {"name": "b", "state": {"is": "listed"}, "models": [{"id": "two"}]},
            {"name": "c", "state": {"is": "listed"}, "models": []},
        ],
    }))
    .expect("they are offers")
}

fn menus() -> Menus {
    Menus {
        model: Some(model("a/one", None, &["low", "high"])),
        mode: Some(PermissionMode::Manual),
        offers: Some(offers()),
    }
}

#[test]
fn there_are_no_menus_before_the_session_said_what_it_is() {
    assert!(Menus::default().options().is_empty());
}

#[test]
fn the_menus_show_what_can_be_chosen() {
    let options = json!(menus().options());
    let ids: Vec<&str> = options
        .as_array()
        .expect("a list")
        .iter()
        .map(|it| it["id"].as_str().expect("text"))
        .collect();
    assert_eq!(ids, ["model", "effort", "mode"]);
    let groups = &options[0]["options"];
    assert_eq!(groups[0]["name"], "Alpha");
    assert_eq!(
        groups[0]["options"],
        json!([
            {"value": "a/one", "name": "One", "description": "a/one"},
        ])
    );
    assert_eq!(groups[1]["options"][0]["value"], "b/two");
    assert_eq!(groups.as_array().map(Vec::len), Some(2));
    assert_eq!(options[1]["currentValue"], "default");
    assert_eq!(options[2]["currentValue"], "manual");
}

#[test]
fn the_model_in_use_is_always_there() {
    let mut menus = menus();
    menus.model = Some(model("a/off", Some("max"), &["low"]));
    let options = json!(menus.options());
    assert!(options[0]["options"][0].to_string().contains("a/off"));
    assert!(options[1]["options"].to_string().contains("max"));
    menus.model = Some(model("gone/three", None, &[]));
    let options = json!(menus.options());
    assert_eq!(options[0]["options"][0]["options"][0]["name"], "three");
    // One without levels has no menu for them.
    assert_eq!(options[1]["id"], "mode");
    menus.offers = None;
    // One group needs no heading.
    assert_eq!(
        json!(menus.options())[0]["options"][0]["value"],
        "gone/three"
    );
}

#[test]
fn a_choice_is_set_and_shown() {
    let mut menus = menus();
    for (id, value, set) in [
        ("model", "b/two", Set::Model("b/two".to_owned())),
        ("effort", "high", Set::Effort(Some("high".to_owned()))),
        ("effort", "default", Set::Effort(None)),
        ("mode", "auto", Set::Mode(PermissionMode::Auto)),
    ] {
        assert_eq!(menus.set(id, &json!(value)).expect("it is offered"), set);
        menus.was_set(set);
        let options = json!(menus.options());
        let mut options = options.as_array().expect("a list").iter();
        let shown = options
            .find(|option| option["id"] == id)
            .expect("it is there");
        assert_eq!(shown["currentValue"], value);
    }
}

#[test]
fn what_is_not_offered_is_refused() {
    for (id, value) in [
        ("model", json!("x/y")),
        ("mode", json!(true)),
        ("other", json!("a")),
    ] {
        let error = menus().set(id, &value).expect_err("it is refused");
        assert_eq!(error.code, INVALID_PARAMS);
        assert!(error.message.contains(id), "{}", error.message);
    }
}

fn known() -> Vec<SlashState> {
    let command = |name: &str, usage: &str, opens: bool| {
        json!({
            "name": name, "usage": usage, "summary": "Does it", "aliases": [format!("{name}2")],
            "cancellable": false, "echoed": false, "opens": opens,
        })
    };
    let known = json!([
        command("compact", "[about]", false),
        command("sessions", "", true)
    ]);
    serde_json::from_value(known).expect("they are commands")
}

#[test]
fn a_command_that_takes_a_screen_is_not_offered() {
    let offered = json!(commands(&known()));
    let wanted = json!([
        {"name": "compact", "description": "Does it", "input": {"hint": "[about]"}},
    ]);
    assert_eq!(offered, wanted);
}

#[test]
fn a_command_is_known_by_its_name_or_another() {
    let known = known();
    let found = |text: &str| {
        command_in(text, &known).map(|(it, args)| (it.doc.name.clone(), args.to_owned()))
    };
    assert_eq!(
        found(" /compact  the tests "),
        Some(("compact".to_owned(), "the tests".to_owned()))
    );
    assert_eq!(
        found("/sessions2"),
        Some(("sessions".to_owned(), String::new()))
    );
    assert_eq!(found("/usr/bin is a folder"), None);
    assert_eq!(found("compact"), None);
}
