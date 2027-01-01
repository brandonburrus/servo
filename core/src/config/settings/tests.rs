use std::path::PathBuf;

use serde_json::json;
use servo_agent_plugin_sdk::ConfigApply;

use super::*;

fn schema() -> Value {
    json!({"properties": {
        "$schema": {"type": "string"},
        "experimental": {"type": "object"},
        "theme": {"type": "string", "default": "dark", "description": "The colors."},
        "retired": false,
        "session": {"type": "object", "properties": {
            "auto_title": {"type": ["boolean", "null"], "default": true},
        }},
        "voice": {"properties": {
            "disabled": {"type": "boolean", "default": false},
            "limit": {"type": ["null", "integer"]},
            "record": {"enum": ["toggle", "hold"], "default": "toggle"},
            "rate": {"type": "number"},
            "words": {"type": "array"},
            "size": {"oneOf": [
                {"const": "small", "description": "Fast."},
                {"enum": ["medium", "large"]},
            ]},
            "from": {"oneOf": [{"const": "auto"}, {"type": "integer"}]},
        }},
        "mcp": {"properties": {"servers": {"type": "object", "properties": {}}}},
    }})
}

fn user(settings: Value) -> UserConfig {
    UserConfig {
        path: PathBuf::from("/home/me/.servo/config.json"),
        text: None,
        settings,
    }
}

fn in_force(key: &[&str], value: Value, source: &str, waits_for_trust: bool) -> ResolvedSetting {
    ResolvedSetting {
        key: key.iter().map(|&name| name.to_owned()).collect(),
        value,
        source: source.to_owned(),
        waits_for_trust,
    }
}

fn setting(settings: &[ConfigSetting], key: &str) -> ConfigSetting {
    let mut all = settings.iter();
    all.find(|setting| setting.key == key).unwrap().clone()
}

#[test]
fn each_setting_is_listed_once_by_its_whole_key() {
    let settings = settings(&schema(), &user(json!({})), &[]);

    let keys: Vec<&str> = settings.iter().map(|setting| &*setting.key).collect();
    assert_eq!(
        keys,
        [
            "mcp.servers",
            "session.auto_title",
            "theme",
            "voice.from",
            "voice.limit",
            "voice.rate",
            "voice.record",
            "voice.size",
            "voice.words",
        ],
        "what is refused, or has a place of its own, is left out"
    );
    let theme = setting(&settings, "theme");
    assert_eq!(theme.about, "The colors.");
    assert_eq!(theme.default, Some(json!("dark")));
    assert_eq!((theme.set, theme.overridden), (None, None));
}

#[test]
fn a_setting_says_what_it_takes() {
    let settings = settings(&schema(), &user(json!({})), &[]);
    let choice = |words: &[&str]| {
        ConfigSettingKind::Choice(words.iter().map(|&word| word.to_owned()).collect())
    };

    for (key, kind) in [
        ("theme", ConfigSettingKind::Text),
        ("session.auto_title", ConfigSettingKind::Switch),
        ("voice.limit", ConfigSettingKind::Number),
        ("voice.rate", ConfigSettingKind::Number),
        ("voice.record", choice(&["toggle", "hold"])),
        ("voice.size", choice(&["small", "medium", "large"])),
        ("voice.words", ConfigSettingKind::Json),
        ("voice.from", ConfigSettingKind::Json),
        ("mcp.servers", ConfigSettingKind::Json),
    ] {
        assert_eq!(setting(&settings, key).kind, kind, "{key}");
    }
}

#[test]
fn what_the_user_config_sets_is_kept_even_where_the_list_would_leave_it_out() {
    let user = user(json!({"theme": "light", "voice": {"disabled": true}}));

    let settings = settings(&schema(), &user, &[]);

    assert_eq!(setting(&settings, "theme").set, Some(json!("light")));
    assert_eq!(setting(&settings, "voice.disabled").set, Some(json!(true)));
}

#[test]
fn a_setting_says_what_wins_over_the_user_config() {
    let user = user(json!({"theme": "light", "voice": {"record": "hold"}}));
    let project = "/shop/.servo.json";
    let mine = user.path.display().to_string();
    let layers = [
        in_force(&["theme"], json!("dark"), project, false),
        in_force(&["voice", "record"], json!("hold"), &mine, false),
        in_force(&["voice", "rate"], json!(2), project, true),
        in_force(
            &["mcp", "servers", "docs"],
            json!({"url": "x"}),
            "-c",
            false,
        ),
    ];

    let settings = settings(&schema(), &user, &layers);

    let over = |key: &str| setting(&settings, key).overridden;
    assert_eq!(
        over("theme"),
        Some(ConfigOverridden::new(json!("dark"), project))
    );
    assert_eq!(over("voice.record"), None, "it is the user's own value");
    assert_eq!(over("voice.rate"), None, "its project is not trusted yet");
    assert_eq!(
        over("mcp.servers"),
        Some(ConfigOverridden::new(json!({"docs": {"url": "x"}}), "-c")),
        "a map is one setting, whatever is in it"
    );
}

#[test]
fn a_setting_says_when_a_change_to_it_applies() {
    let settings = settings(&schema(), &user(json!({})), &[]);

    let applies = |key: &str| setting(&settings, key).apply;
    assert_eq!(applies("mcp.servers"), ConfigApply::Reload);
    assert_eq!(applies("theme"), super::applies(&["theme".to_owned()]));
}
