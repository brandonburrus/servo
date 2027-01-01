use super::*;
use serde_json::json;

fn edit(change: SettingChange, scope: ConfigScope, file: Option<&str>) -> SettingEdit {
    SettingEdit {
        plugin: "mcp".to_owned(),
        path: vec!["servers".to_owned(), "github".to_owned()],
        change,
        scope,
        file: file.map(PathBuf::from),
        keep_trust: false,
    }
}

/// Every field is part of what is asked of the host, so a difference in any one
/// of them is a different request.
#[test]
fn edits_differing_in_any_field_are_different_requests() {
    let base = edit(SettingChange::Remove, ConfigScope::User, None);

    assert_ne!(
        base,
        edit(SettingChange::Remove, ConfigScope::Project, None)
    );
    assert_ne!(
        base,
        edit(SettingChange::Remove, ConfigScope::User, Some("/u.json"))
    );
    assert_ne!(
        base,
        edit(SettingChange::Set(json!(null)), ConfigScope::User, None)
    );
    let mut other_path = base.clone();
    other_path.path.pop();
    assert_ne!(base, other_path);
    let mut other_plugin = base.clone();
    other_plugin.plugin = "jobs".to_owned();
    assert_ne!(base, other_plugin);
}

/// `Set` carries the value as written, including values that look empty.
#[test]
fn setting_to_null_is_not_removing() {
    assert_ne!(SettingChange::Set(Value::Null), SettingChange::Remove);
    assert_eq!(
        SettingChange::Set(json!({ "a": [1, 2] })),
        SettingChange::Set(json!({ "a": [1, 2] }))
    );
}

#[test]
fn a_report_names_the_file_and_whether_it_changed() {
    let report = SettingEditReport {
        file: PathBuf::from("/repo/.servo.json"),
        changed: true,
    };
    assert_eq!(report.clone(), report);
    assert_ne!(
        report,
        SettingEditReport {
            changed: false,
            ..report.clone()
        }
    );
}
