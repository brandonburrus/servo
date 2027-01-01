use serde_json::json;
use servo_agent_plugin_sdk::ConfigOverridden;

use super::*;

fn setting(key: &str, kind: ConfigSettingKind) -> ConfigSetting {
    ConfigSetting::new(key, "What it does. And more.", kind, ConfigApply::Reload)
}

fn choice(words: &[&str]) -> ConfigSettingKind {
    ConfigSettingKind::Choice(words.iter().map(|&word| word.to_owned()).collect())
}

/// A theme and a recording key that the person set, and some they did not.
fn some() -> Vec<ConfigSetting> {
    vec![
        setting(
            "budgets.system_prompt_warn_limit",
            ConfigSettingKind::Number,
        )
        .with_default(Some(json!(10_000))),
        setting("mystery.depth", ConfigSettingKind::Number),
        setting("theme", ConfigSettingKind::Text)
            .with_default(Some(json!("dark")))
            .with_set(Some(json!("light"))),
        setting("voice.hook_timeout_s", ConfigSettingKind::Number),
        setting("voice.language", ConfigSettingKind::Text).with_default(Some(json!("en"))),
        setting("voice.record", choice(&["toggle", "hold"]))
            .with_default(Some(json!("toggle")))
            .with_set(Some(json!("hold"))),
    ]
}

/// The names of the rows that are within `within`, headings as they are written.
fn names(browser: &Browser, within: Option<usize>) -> Vec<String> {
    let rows = browser.rows.iter().filter(|row| row.within == within);
    rows.map(|row| row.name.clone().unwrap_or_else(|| row.text.clone()))
        .collect()
}

fn place(browser: &Browser, name: &str) -> usize {
    let mut rows = browser.rows.iter();
    rows.rposition(|row| row.name.as_deref() == Some(name))
        .unwrap_or_else(|| panic!("no row {name}"))
}

fn field(parts: &[PagePart], name: &str) -> Option<String> {
    parts.iter().find_map(|part| match part {
        PagePart::Field {
            name: one, value, ..
        } if one == name => Some(value.clone()),
        _ => None,
    })
}

#[test]
fn what_the_person_set_comes_before_the_subjects() {
    let browser = Settings::new(some(), &Scope::All).browser();

    assert_eq!(
        names(&browser, None),
        [
            "Set by you",
            "theme",
            "voice.record",
            "All settings",
            "Limits",
            "Theme",
            "Voice",
            "mystery",
            "Hook timeouts",
        ]
    );
    let voice = place(&browser, "Voice");
    assert_eq!(
        names(&browser, Some(voice)),
        ["voice.language", "voice.record"]
    );
    assert!(browser.rows[voice].text.ends_with("2 settings"));
}

#[test]
fn with_nothing_set_there_is_no_heading_for_it() {
    let settings = vec![setting("theme", ConfigSettingKind::Text)];

    let browser = Settings::new(settings, &Scope::All).browser();

    assert_eq!(names(&browser, None), ["All settings", "Theme"]);
    assert!(browser.rows[1].text.ends_with("1 setting"));
}

#[test]
fn a_plugin_lists_only_what_it_reads() {
    let page = Settings::new(some(), &Scope::Plugin("voice".to_owned()));
    let browser = page.browser();

    assert_eq!(
        names(&browser, None),
        ["voice.hook_timeout_s", "voice.language", "voice.record"]
    );
    assert_eq!(page.called("voice.language").unwrap().key, "voice.language");
}

#[test]
fn a_subject_says_what_its_settings_are() {
    let page = Settings::new(some(), &Scope::All);
    let voice = place(&page.browser(), "Voice");

    let parts = page.read(voice, Sheet::Details);

    assert!(page.setting(voice).is_none());
    assert_eq!(field(&parts, "voice.language").as_deref(), Some("en"));
    assert_eq!(field(&parts, "voice.record").as_deref(), Some("hold"));
    let page = Settings::new(some(), &Scope::All);
    let mystery = place(&page.browser(), "mystery");
    let parts = page.read(mystery, Sheet::Details);
    assert_eq!(field(&parts, "mystery.depth").as_deref(), Some("not set"));
}

#[test]
fn a_setting_says_its_value_and_when_a_change_applies() {
    let mut settings = some();
    settings[5].apply = ConfigApply::NextSession;
    settings[2].apply = ConfigApply::Restart;
    let page = Settings::new(settings, &Scope::All);
    let browser = page.browser();
    let details = |name: &str| page.read(place(&browser, name), Sheet::Details);

    let record = details("voice.record");
    assert_eq!(record[0], PagePart::text("What it does. And more."));
    assert_eq!(field(&record, "Value").as_deref(), Some("hold"));
    assert_eq!(field(&record, "Default").as_deref(), Some("toggle"));
    assert_eq!(field(&record, "Choices").as_deref(), Some("toggle, hold"));
    assert_eq!(
        field(&record, "Applies").as_deref(),
        Some("In your next session")
    );
    let language = details("voice.language");
    assert_eq!(
        field(&language, "Value").as_deref(),
        Some("en, the default")
    );
    assert_eq!(field(&language, "Default"), None);
    assert_eq!(field(&language, "Applies").as_deref(), Some("At once"));
    let depth = details("mystery.depth");
    assert_eq!(field(&depth, "Value").as_deref(), Some("not set"));
    let theme = details("theme");
    assert_eq!(
        field(&theme, "Applies").as_deref(),
        Some("When you start Servo again")
    );
    assert_eq!(
        theme.last(),
        Some(&PagePart::note("/theme shows each one as you pick it."))
    );
    assert_eq!(page.read(0, Sheet::Details), [], "a heading has none");
    assert_eq!(page.read(99, Sheet::Details), [], "nor has no row at all");
}

#[test]
fn a_setting_says_what_is_used_instead_of_it() {
    for (source, says) in [
        ("/shop/.servo.json", "This project's .servo.json"),
        ("-c", "The -c that Servo was started with"),
        ("$SERVO_MODEL", "$SERVO_MODEL"),
    ] {
        let over = setting("theme", ConfigSettingKind::Text)
            .with_overridden(Some(ConfigOverridden::new(json!("dark"), source)));
        let page = Settings::new(vec![over], &Scope::Plugin("theme".to_owned()));

        assert_eq!(page.browser().rows[0].mark.text, "!");
        assert_eq!(
            field(&page.read(0, Sheet::Details), "Here").unwrap(),
            format!("{says} sets it to dark, and that is what is used here.")
        );
    }
}

#[test]
fn every_part_of_the_permissions_points_at_their_page() {
    let mode = setting("permissions.mode", ConfigSettingKind::Text);
    let page = Settings::new(vec![mode], &Scope::Plugin("permissions".to_owned()));

    assert_eq!(
        page.read(0, Sheet::Details).last(),
        Some(&PagePart::note("/permissions shows them all together."))
    );
}

#[test]
fn a_search_finds_each_setting_once_where_it_belongs() {
    let page = Settings::new(some(), &Scope::All);
    let browser = page.browser();

    assert_eq!(page.find("RECORD"), [place(&browser, "voice.record")]);
    assert_eq!(page.find("light"), [place(&browser, "theme")]);
    assert_eq!(
        page.find("voice."),
        [
            place(&browser, "voice.language"),
            place(&browser, "voice.record"),
            place(&browser, "voice.hook_timeout_s"),
        ]
    );
    assert_eq!(page.find("limits"), [place(&browser, "Limits")]);
    assert!(page.find("nowhere").is_empty());
}

#[test]
fn a_choice_starts_on_what_it_is_now() {
    let record = setting("voice.record", choice(&["toggle", "hold"]))
        .with_default(Some(json!("toggle")))
        .with_set(Some(json!("hold")));
    let pick = |choices: &[&str], default, start| Edit::Pick {
        choices: choices.iter().map(|&one| one.to_owned()).collect(),
        default,
        start,
    };
    assert_eq!(edit(&record), pick(&["toggle", "hold"], Some(0), 1));
    let auto = setting("voice.auto", ConfigSettingKind::Switch).with_default(Some(json!(false)));
    assert_eq!(edit(&auto), pick(&["true", "false"], Some(1), 1));
    let unset = setting("voice.auto", ConfigSettingKind::Switch);
    assert_eq!(edit(&unset), pick(&["true", "false"], None, 0));
}

#[test]
fn a_field_starts_with_what_it_is_now() {
    let words = setting("voice.words", ConfigSettingKind::Json);
    assert_eq!(edit(&words), Edit::Write(String::new()));
    let words = words.with_set(Some(json!(["a", "b"])));
    assert_eq!(edit(&words), Edit::Write(r#"["a","b"]"#.to_owned()));
    let language =
        setting("voice.language", ConfigSettingKind::Text).with_default(Some(json!("en")));
    assert_eq!(edit(&language), Edit::Write("en".to_owned()));
}

#[test]
fn a_typed_value_is_read_as_what_the_setting_takes() {
    use ConfigSettingKind::{Json, Number, Switch, Text};

    for (kind, text, value) in [
        (Text, " 16GiB ", "\"16GiB\""),
        (Text, "12", "\"12\""),
        (choice(&["a"]), "a", "\"a\""),
        (Switch, "true", "true"),
        (Number, "0.5", "0.5"),
        (Json, "[\"a\", 1]", "[\"a\",1]"),
    ] {
        assert_eq!(typed(&kind, text).as_deref(), Ok(value), "{text}");
    }
    for (kind, text, why) in [
        (Text, "  ", "Give a value"),
        (Number, "many", "This has to be a number"),
        (Number, "[1]", "This has to be a number"),
        (Json, "[a", "This has to be JSON: "),
    ] {
        let refused = typed(&kind, text).unwrap_err();
        assert!(refused.starts_with(why), "{refused}");
    }
}

#[test]
fn a_change_says_when_it_counts() {
    let change = |changed| ConfigChange::new("theme", ConfigApply::Reload).with_changed(changed);
    let said = |set, reached| said(&change(true), set, Some(reached));

    assert_eq!(said(true, Reached::Now), "Saved theme");
    assert_eq!(
        said(true, Reached::AfterTurn),
        "Saved theme, for when this turn ends"
    );
    assert_eq!(
        said(true, Reached::Later(ConfigApply::NextSession)),
        "Saved theme, for your next session"
    );
    assert_eq!(
        said(false, Reached::Later(ConfigApply::Restart)),
        "theme is back to its default, for when you start Servo again"
    );
    assert_eq!(
        super::said(&change(false), true, None),
        "theme already is that"
    );
    assert_eq!(
        super::said(&change(false), false, None),
        "theme already is its default"
    );
}

#[test]
fn a_row_says_what_can_be_done_to_it() {
    let page = Settings::new(some(), &Scope::All);
    let browser = page.browser();
    let can = |row: &BrowserRow| -> Vec<String> {
        row.actions.iter().map(|action| action.id.clone()).collect()
    };
    assert_eq!(browser.rows[1].id, "yours:theme");
    assert_eq!(can(&browser.rows[1]), [CHANGE, DEFAULT]);
    assert_eq!(
        can(&browser.rows[place(&browser, "voice.language")]),
        [CHANGE]
    );
    assert_eq!(can(&browser.rows[place(&browser, "Voice")]), [""; 0]);
    assert_eq!(page.called("yours:theme").unwrap().key, "theme");
    assert_eq!(page.called("theme").unwrap().key, "theme");
    assert!(page.called("Voice").is_none());
}
