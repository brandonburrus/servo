use serde_json::{Map, json};

use super::*;

fn read(block: Value) -> Result<Settings> {
    let Value::Object(block) = block else {
        panic!("a block");
    };
    Settings::read(&PluginConfig::new(block))
}

fn refused(block: Value) -> String {
    read(block).expect_err("it is refused").to_string()
}

#[test]
fn an_empty_block_is_english_that_toggles_for_five_minutes() {
    let settings = Settings::read(&PluginConfig::new(Map::new())).unwrap();
    assert_eq!(settings, Settings::default());
    assert_eq!(settings.language, Language::English);
    assert_eq!(settings.record, RecordMode::Toggle);
    assert_eq!(settings.max_recording_s, 300);
}

#[test]
fn every_setting_is_read() {
    let settings =
        read(json!({ "language": "de-de", "record": "hold", "max_recording_s": 60 })).unwrap();
    assert_eq!(settings.language, Language::Locale("de-DE"));
    assert_eq!(settings.record, RecordMode::Hold);
    assert_eq!(settings.max_recording_s, 60);
    let settings = read(json!({ "language": "auto" })).unwrap();
    assert_eq!(settings.language, Language::Detected);
}

#[test]
fn a_locale_it_does_not_transcribe_lists_the_ones_it_does() {
    // The model knows its script and cannot transcribe it.
    let said = refused(json!({ "language": "el-GR" }));
    assert!(said.contains("voice.language is \"el-GR\""), "{said}");
    assert!(said.contains("ar-AR") && said.contains("zh-CN"), "{said}");
    let said = refused(json!({ "language": "de" }));
    assert!(said.contains("did you mean \"de-DE\"?"), "{said}");
}

#[test]
fn a_value_of_the_wrong_kind_names_its_key() {
    for (block, key) in [
        (json!({ "language": 1 }), "voice.language"),
        (json!({ "record": "press" }), "voice.record"),
        (json!({ "record": true }), "voice.record"),
        (json!({ "max_recording_s": 0 }), "voice.max_recording_s"),
        (json!({ "max_recording_s": "5m" }), "voice.max_recording_s"),
    ] {
        let said = refused(block);
        assert!(said.contains(key), "{said}");
    }
    assert!(refused(json!({ "model": "big" })).contains("model"));
}
