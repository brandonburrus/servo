use super::*;
use serde_json::{Value, json};

fn read(settings: Value) -> Result<Config> {
    let Value::Object(settings) = settings else {
        panic!("a block is an object");
    };
    Config::read(&PluginConfig::new(settings))
}

#[test]
fn nothing_is_chosen_until_a_setting_is_there() {
    assert_eq!(read(json!({})).expect("fine"), Config::default());
    let limits = read(json!({ "limits": { "fixes": 9 } })).expect("fine");
    assert_eq!((limits.defaults, limits.limits.fixes), (None, 9));
    let chosen = read(json!({ "reply": false, "merge": "none" })).expect("fine");
    let expected = Settings {
        reply: false,
        merge: Merge::None,
        ..Settings::default()
    };
    assert_eq!(chosen.defaults, Some(expected));
}

#[test]
fn a_value_that_it_cannot_have_is_refused() {
    for (settings, why) in [
        (
            json!({ "limits": { "fixes": 0 } }),
            "auto_merge.limits.fixes is 0",
        ),
        (
            json!({ "limits": { "same_check": 0 } }),
            "limits.same_check is 0",
        ),
        (json!({ "limits": { "cost": -1 } }), "limits.cost is -1"),
        (json!({ "merge": "maybe" }), "maybe"),
        (json!({ "enabled": true }), "enabled"),
    ] {
        let error = read(settings.clone()).expect_err("refused").to_string();
        assert!(error.contains(why), "{settings}: {error}");
    }
}

#[test]
fn a_sentence_says_what_it_does() {
    assert_eq!(Settings::NOTHING.says(), "doesn't merge");
    let one = Settings {
        ci: true,
        ..Settings::NOTHING
    };
    assert_eq!(one.says(), "looks after failed checks, doesn't merge");
    let two = Settings {
        conflicts: true,
        merge: Merge::Auto,
        ..one
    };
    assert_eq!(
        two.says(),
        "looks after failed checks and conflicts, merges once it is ready"
    );
}

#[test]
fn no_project_decides_any_of_it() {
    let keys: Vec<String> = NARROW.iter().map(|rule| format!("{rule:?}")).collect();
    for key in [
        "conflicts",
        "ci",
        "comments",
        "resolve",
        "reply",
        "merge",
        "limits",
    ] {
        assert!(keys.iter().any(|rule| rule.contains(key)), "{key}");
    }
}

#[test]
fn each_switch_is_its_own_setting() {
    let names = Switch::ALL.map(Switch::name);
    for name in names.into_iter().chain(["merge", "limits"]) {
        assert!(NARROW.contains(&NarrowRule::user_only(name)), "{name}");
    }
    let every = Switch::ALL
        .into_iter()
        .all(|one| Settings::default().has(one));
    assert!(every, "each is its own field, and on at first");
    for switch in Switch::ALL {
        let mut settings = Settings::NOTHING;
        settings.set(switch, true);
        let on = Switch::ALL.into_iter().filter(|one| settings.has(*one));
        assert!(on.eq([switch]));
    }
}
